//! The methods of `Buffer.prototype` that read or write one number: `readUInt32LE`, `writeDoubleBE`, .. (a
//! port of node v24.22.1's `lib/internal/buffer.js`, MIT; each function names the lines that it follows).
//!
//! ```text
//!  buf.readUInt32LE(4)      a Uint8Array, a place that is an int32, all bytes inside
//!     ├─► quick_read: one load, no host frame (Read, a HostForm), no code of the program can run
//!     └─► else read_steps: this[offset], this[offset + 3], the bounds, then the sum of node, term by term
//!  buf.writeUInt32LE(v, 4)  the same, and `v` is a number in the range
//!     ├─► quick_write (Write)
//!     └─► else write_steps: +v, the range, the bounds, then this[offset++] = .. for each byte
//! ```
//!
//! | Rule | |
//! |---|---|
//! | The receiver | is any value: node reads and writes its elements as properties. An Array gives numbers above 255, a string gives texts (`+` joins them), a BigInt64Array gives BigInts (a TypeError), so the steps work on JS values |
//! | A conversion of `v` | can shrink or detach the view: the bounds are read after it |
//! | One [`Kind`] | is the byte count, the byte order and the type; the kind of a method is a constant of its host function |

use ep9_vm::{
    Args, Cx, HostFn, HostForm, HostMember, HostTable, JsResult, Local, PropAttrs, Throw,
    ToPrimitiveHint,
};

use super::check;
use super::{MAX_LENGTH, UINT8};

// ---- kinds ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Unsigned,
    Signed,
    BigUnsigned,
    BigSigned,
    Float,
}

/// How a number lies in the bytes of a view.
#[derive(Clone, Copy)]
struct Kind {
    of: Type,
    /// 1 to 8.
    size: u8,
    little: bool,
}

/// The bits of a [`Kind`] as a constant argument: the size, 8 for little endian, 16 times the type.
type Code = u8;
const LE: Code = 8;
const BE: Code = 0;
const UINT: Code = 0;
const INT: Code = 16;
const BIG_UINT: Code = 32 | 7;
const BIG_INT: Code = 48 | 7;
const FLOAT: Code = 64 | 3;
const DOUBLE: Code = 64 | 7;
/// (the size less 1)
const B1: Code = 0;
const B2: Code = 1;
const B4: Code = 3;

impl Kind {
    #[inline(always)]
    const fn of(code: Code) -> Kind {
        Kind {
            of: match code >> 4 {
                0 => Type::Unsigned,
                1 => Type::Signed,
                2 => Type::BigUnsigned,
                3 => Type::BigSigned,
                _ => Type::Float,
            },
            size: (code & 7) + 1,
            little: code & LE != 0,
        }
    }

    /// The kind with another count of bytes.
    #[inline(always)]
    const fn sized(self, size: u8) -> Kind {
        Kind { size, ..self }
    }

    /// The least and the greatest value of an integer of at most 6 bytes.
    #[inline(always)]
    fn limits(self) -> (f64, f64) {
        let bits = 8 * u32::from(self.size);
        let (min, max) = match self.of {
            Type::Signed => (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1),
            _ => (0, (1i64 << bits) - 1),
        };
        (min as f64, max as f64)
    }
}

/// The Table 71 rows (`ep9_vm` abi/typed.rs) of the kinds that one load reads.
const INT8: u8 = 0;
const INT16: u8 = 3;
const UINT16: u8 = 4;
const INT32: u8 = 5;
const UINT32: u8 = 6;
const BIGINT64: u8 = 7;
const BIGUINT64: u8 = 8;
const FLOAT32: u8 = 10;
const FLOAT64: u8 = 11;

/// The row of a number of 1, 2, 4 or 8 bytes.
#[inline(always)]
fn row(of: Type, size: u8) -> u8 {
    match (of, size) {
        (Type::BigUnsigned, _) => BIGUINT64,
        (Type::BigSigned, _) => BIGINT64,
        (Type::Float, 4) => FLOAT32,
        (Type::Float, _) => FLOAT64,
        (Type::Signed, 1) => INT8,
        (Type::Signed, 2) => INT16,
        (Type::Signed, _) => INT32,
        (_, 1) => UINT8,
        (_, 2) => UINT16,
        _ => UINT32,
    }
}

// ---- the table -----------------------------------------------------------------------------------

/// The members in the order of node's `addBufferPrototypeMethods` (lib/internal/buffer.js 1001-1066). The
/// functions that node assigns with no name have none.
pub(super) fn table(t: &mut HostTable) {
    t.file("node:internal/buffer");
    big_table(t);
    read_table(t);
    write_table(t);
    float_table(t);
    super::binding::table(t);
}

/// The member `key` with all attributes and the function `f` of the old kind.
#[inline(never)]
pub(super) fn old<'t>(
    t: &'t mut HostTable,
    key: &'static str,
    length: u32,
    f: HostFn,
) -> &'t mut HostMember {
    t.method(key, length, f).attrs(PropAttrs::ALL).constructs()
}

#[inline(never)]
fn same(t: &mut HostTable, key: &'static str, of: &'static str) {
    t.same(key, of).attrs(PropAttrs::ALL);
}

fn read<'t, const K: Code>(
    t: &'t mut HostTable,
    key: &'static str,
    length: u32,
) -> &'t mut HostMember {
    old(t, key, length, read_fn::<K>).short::<Read<K>>(1)
}

fn write<'t, const K: Code>(t: &'t mut HostTable, key: &'static str) -> &'t mut HostMember {
    old(t, key, 1, write_fn::<K>).short::<Write<K>>(2)
}

fn read_sized<const K: Code>(t: &mut HostTable, key: &'static str) {
    old(t, key, 2, read_sized_fn::<K>).short::<ReadSized<K>>(2);
}

fn write_sized<const K: Code>(t: &mut HostTable, key: &'static str) {
    old(t, key, 3, write_sized_fn::<K>);
}

fn big_table(t: &mut HostTable) {
    read::<{ BIG_UINT | LE }>(t, "readBigUInt64LE", 0);
    read::<{ BIG_UINT | BE }>(t, "readBigUInt64BE", 0);
    same(t, "readBigUint64LE", "readBigUInt64LE");
    same(t, "readBigUint64BE", "readBigUInt64BE");
    read::<{ BIG_INT | LE }>(t, "readBigInt64LE", 0);
    read::<{ BIG_INT | BE }>(t, "readBigInt64BE", 0);
    write::<{ BIG_UINT | LE }>(t, "writeBigUInt64LE");
    write::<{ BIG_UINT | BE }>(t, "writeBigUInt64BE");
    same(t, "writeBigUint64LE", "writeBigUInt64LE");
    same(t, "writeBigUint64BE", "writeBigUInt64BE");
    write::<{ BIG_INT | LE }>(t, "writeBigInt64LE");
    write::<{ BIG_INT | BE }>(t, "writeBigInt64BE");
}

fn read_table(t: &mut HostTable) {
    read_sized::<{ UINT | LE }>(t, "readUIntLE");
    read::<{ UINT | B4 | LE }>(t, "readUInt32LE", 1).named("");
    read::<{ UINT | B2 | LE }>(t, "readUInt16LE", 1).named("");
    read::<{ UINT | B1 }>(t, "readUInt8", 1).named("");
    read_sized::<{ UINT | BE }>(t, "readUIntBE");
    read::<{ UINT | B4 | BE }>(t, "readUInt32BE", 1).named("");
    read::<{ UINT | B2 | BE }>(t, "readUInt16BE", 1).named("");
    same(t, "readUintLE", "readUIntLE");
    same(t, "readUint32LE", "readUInt32LE");
    same(t, "readUint16LE", "readUInt16LE");
    same(t, "readUint8", "readUInt8");
    same(t, "readUintBE", "readUIntBE");
    same(t, "readUint32BE", "readUInt32BE");
    same(t, "readUint16BE", "readUInt16BE");
    read_sized::<{ INT | LE }>(t, "readIntLE");
    read::<{ INT | B4 | LE }>(t, "readInt32LE", 1).named("");
    read::<{ INT | B2 | LE }>(t, "readInt16LE", 1).named("");
    read::<{ INT | B1 }>(t, "readInt8", 1).named("");
    read_sized::<{ INT | BE }>(t, "readIntBE");
    read::<{ INT | B4 | BE }>(t, "readInt32BE", 1).named("");
    read::<{ INT | B2 | BE }>(t, "readInt16BE", 1).named("");
}

fn write_table(t: &mut HostTable) {
    write_sized::<{ UINT | LE }>(t, "writeUIntLE");
    write::<{ UINT | B4 | LE }>(t, "writeUInt32LE");
    write::<{ UINT | B2 | LE }>(t, "writeUInt16LE");
    write::<{ UINT | B1 }>(t, "writeUInt8");
    write_sized::<{ UINT | BE }>(t, "writeUIntBE");
    write::<{ UINT | B4 | BE }>(t, "writeUInt32BE");
    write::<{ UINT | B2 | BE }>(t, "writeUInt16BE");
    same(t, "writeUintLE", "writeUIntLE");
    same(t, "writeUint32LE", "writeUInt32LE");
    same(t, "writeUint16LE", "writeUInt16LE");
    same(t, "writeUint8", "writeUInt8");
    same(t, "writeUintBE", "writeUIntBE");
    same(t, "writeUint32BE", "writeUInt32BE");
    same(t, "writeUint16BE", "writeUInt16BE");
    write_sized::<{ INT | LE }>(t, "writeIntLE");
    write::<{ INT | B4 | LE }>(t, "writeInt32LE");
    write::<{ INT | B2 | LE }>(t, "writeInt16LE");
    write::<{ INT | B1 }>(t, "writeInt8");
    write_sized::<{ INT | BE }>(t, "writeIntBE");
    write::<{ INT | B4 | BE }>(t, "writeInt32BE");
    write::<{ INT | B2 | BE }>(t, "writeInt16BE");
}

/// (node takes the function by the byte order of the machine: "forwards" is the order of its memory)
fn float_table(t: &mut HostTable) {
    read::<{ FLOAT | LE }>(t, "readFloatLE", 0).named("readFloatForwards");
    read::<{ FLOAT | BE }>(t, "readFloatBE", 0).named("readFloatBackwards");
    read::<{ DOUBLE | LE }>(t, "readDoubleLE", 0).named("readDoubleForwards");
    read::<{ DOUBLE | BE }>(t, "readDoubleBE", 0).named("readDoubleBackwards");
    write::<{ FLOAT | LE }>(t, "writeFloatLE").named("writeFloatForwards");
    write::<{ FLOAT | BE }>(t, "writeFloatBE").named("writeFloatBackwards");
    write::<{ DOUBLE | LE }>(t, "writeDoubleLE").named("writeDoubleForwards");
    write::<{ DOUBLE | BE }>(t, "writeDoubleBE").named("writeDoubleBackwards");
}

// ---- the functions -------------------------------------------------------------------------------

/// `new f(..)` for the function `steps` of the old kind, else its steps.
#[inline(always)]
fn run<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
    steps: check::Steps,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return steps(cx, this, args);
    }
    check::run_by_new(cx, args, new_target, steps)
}

/// An argument with the default value 0.
#[inline(always)]
fn or_zero(v: Local<'_>) -> Local<'_> {
    if v.is_undefined() { Local::int32(0) } else { v }
}

fn read_fn<'s, const K: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, this, args, new_target, |cx, this, args| {
        read_one(cx, this, or_zero(args.get(0)), Kind::of(K))
    })
}

/// `readUIntLE(offset, byteLength)` and its 3 like (175-191, 279-295, 344-360, 433-449).
fn read_sized_fn<'s, const K: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, this, args, new_target, |cx, this, args| {
        let (offset, size) = (args.get(0), args.get(1));
        if offset.is_undefined() {
            return Err(check::invalid_type(cx, "offset", &["number"], offset));
        }
        match known_size(size) {
            Some(size) => read_one(cx, this, offset, Kind::of(K).sized(size)),
            None => Err(bounds_error(cx, size, 6.0, Some("byteLength"))),
        }
    })
}

fn write_fn<'s, const K: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, this, args, new_target, |cx, this, args| {
        write_one(cx, this, args.get(0), or_zero(args.get(1)), Kind::of(K))
    })
}

/// `writeUIntLE(value, offset, byteLength)` and its 3 like (640-656, 757-773, 858-874, 890-906).
fn write_sized_fn<'s, const K: Code>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    run(cx, this, args, new_target, |cx, this, args| {
        let size = args.get(2);
        match known_size(size) {
            Some(size) => {
                let kind = Kind::of(K).sized(size);
                write_one(cx, this, args.get(0), args.get(1), kind)
            }
            None => Err(bounds_error(cx, size, 6.0, Some("byteLength"))),
        }
    })
}

/// The argument `byteLength` if it is one of 1 to 6.
#[inline(always)]
fn known_size(v: Local<'_>) -> Option<u8> {
    let n = u8::try_from(whole(v)?).ok()?;
    (1..=6).contains(&n).then_some(n)
}

/// The number `v` as an int32, if it is one. (The engine can hold a whole number as a double; -0 is the
/// place 0.)
#[inline(always)]
fn whole(v: Local<'_>) -> Option<i32> {
    match v.as_int32() {
        Some(n) => Some(n),
        None => {
            let n = v.as_number()?;
            Some(n as i32).filter(|i| f64::from(*i) == n)
        }
    }
}

fn read_one<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> JsResult<Local<'s>> {
    match read_some(cx, this, offset, kind) {
        Some(v) => Ok(v),
        None => read_steps(cx, this, offset, kind),
    }
}

fn write_one<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> JsResult<Local<'s>> {
    match write_some(cx, this, value, offset, kind) {
        Some(v) => Ok(v),
        None => write_steps(cx, this, value, offset, kind),
    }
}

// ---- the short way -------------------------------------------------------------------------------

/// `buf.readUInt32LE(offset)` with no host frame.
struct Read<const K: Code>;

impl<const K: Code> HostForm for Read<K> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        offset: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let kind = Kind::of(K);
        if kind.size == 1 {
            return quick_read(cx, this, offset, kind);
        }
        read_some(cx, this, offset, kind)
    }
}

/// `buf.readUIntLE(offset, byteLength)` with no host frame.
struct ReadSized<const K: Code>;

impl<const K: Code> HostForm for ReadSized<K> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        offset: Local<'s>,
        size: Local<'s>,
    ) -> Option<Local<'s>> {
        read_some(cx, this, offset, Kind::of(K).sized(known_size(size)?))
    }
}

/// `buf.writeUInt32LE(value, offset)` with no host frame.
struct Write<const K: Code>;

impl<const K: Code> HostForm for Write<K> {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        value: Local<'s>,
        offset: Local<'s>,
    ) -> Option<Local<'s>> {
        let kind = Kind::of(K);
        if kind.size == 1 {
            return quick_write(cx, this, value, offset, kind);
        }
        write_some(cx, this, value, offset, kind)
    }
}

/// The int32 `offset` as a place in the Uint8Array `v` with `size` bytes behind it. `None`: the steps of node
/// must look at the call.
#[inline(always)]
fn inside<'s>(cx: &mut Cx<'s>, v: Local<'s>, offset: Local<'s>, size: u8) -> Option<u64> {
    if cx.typed_array_element(v) != Some(UINT8) {
        return None;
    }
    let at = u64::try_from(whole(offset)?).ok()?;
    // (a TypedArray: no error)
    let len = cx.typed_array_length(v).ok()??;
    (at + u64::from(size) <= len).then_some(at)
}

/// The parts of a number of 3, 5 or 6 bytes: the size of the low one, the size of the high one, and the
/// places of both.
#[inline(always)]
fn halves(kind: Kind) -> (u8, u8, u64, u64) {
    let low = if kind.size == 3 { 2 } else { 4 };
    let high = kind.size - low;
    if kind.little {
        (low, high, 0, low.into())
    } else {
        (low, high, high.into(), 0)
    }
}

/// [`quick_read`] for each kind: one copy of the code (a copy for each function is 26 KB more).
#[inline(never)]
fn read_some<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> Option<Local<'s>> {
    quick_read(cx, v, offset, kind)
}

/// [`quick_write`] for each kind, as [`read_some`].
#[inline(never)]
fn write_some<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> Option<Local<'s>> {
    quick_write(cx, v, value, offset, kind)
}

/// The number at `offset`, if no step of node could run code of the program or throw ([`inside`]). The loads
/// check their range again, against the buffer.
#[inline(always)]
fn quick_read<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> Option<Local<'s>> {
    let at = inside(cx, v, offset, kind.size)?;
    if kind.size == 1 {
        let byte = cx.typed_element(v, at);
        return match kind.of {
            Type::Signed => Some(Local::int32(i32::from(byte.as_int32()? as u8 as i8))),
            _ => Some(byte),
        };
    }
    let at = at + cx.typed_array_byte_offset(v).ok()?;
    let buffer = cx.typed_array_buffer(v).ok()?;
    if matches!(kind.size, 2 | 4 | 8) {
        let row = row(kind.of, kind.size);
        return cx.get_value_from_buffer(buffer, at, row, kind.little).ok();
    }
    let (low, high, low_at, high_at) = halves(kind);
    let factor = if low == 2 { 65_536.0 } else { 4_294_967_296.0 };
    let low_row = row(Type::Unsigned, low);
    let low = cx
        .get_value_from_buffer(buffer, at + low_at, low_row, kind.little)
        .ok()?;
    let high = cx
        .get_value_from_buffer(buffer, at + high_at, row(kind.of, high), kind.little)
        .ok()?;
    Some(Local::number(high.as_number()? * factor + low.as_number()?))
}

/// Writes the number `value` of the type and the range of `kind` at `offset`, under the conditions of
/// [`quick_read`]: the place behind it. `None`: nothing is written.
#[inline(always)]
fn quick_write<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> Option<Local<'s>> {
    let at = inside(cx, v, offset, kind.size)?;
    match kind.of {
        Type::Float => {
            value.as_number()?;
        }
        Type::BigUnsigned | Type::BigSigned => {
            if !cx.is_bigint(value) {
                return None;
            }
            let n = cx.bigint_to_i128(value)?;
            let fits = match kind.of {
                Type::BigSigned => i64::try_from(n).is_ok(),
                _ => u64::try_from(n).is_ok(),
            };
            if !fits {
                return None;
            }
        }
        Type::Unsigned | Type::Signed => {
            let (min, max) = kind.limits();
            let n = value.as_number()?;
            // (NaN is in no range, and node writes it as 0: the steps do that)
            if !(min..=max).contains(&n) {
                return None;
            }
        }
    }
    let next = Local::number((at + u64::from(kind.size)) as f64);
    if kind.size == 1 {
        cx.typed_put(v, at, value).ok()?;
        return Some(next);
    }
    let at = at + cx.typed_array_byte_offset(v).ok()?;
    let buffer = cx.typed_array_buffer(v).ok()?;
    if matches!(kind.size, 2 | 4 | 8) {
        let row = row(kind.of, kind.size);
        cx.set_value_in_buffer(buffer, at, row, value, kind.little)
            .ok()?;
        return Some(next);
    }
    let n = value.as_number()?;
    let (low, high, low_at, high_at) = halves(kind);
    // node: the low bits are those of `value >>> 8`, which cuts the fraction off; above 4 bytes the high
    // ones are those of `Math.floor(value * 2 ** -32)`.
    let top = if low == 2 {
        (n as i64) >> 16
    } else {
        floor(n) >> 32
    };
    for (size, from, part) in [
        (low, low_at, n as i64 & 0xFFFF_FFFF),
        (high, high_at, top & 0xFFFF),
    ] {
        let row = row(Type::Unsigned, size);
        let part = Local::number(part as f64);
        cx.set_value_in_buffer(buffer, at + from, row, part, kind.little)
            .ok()?;
    }
    Some(next)
}

/// `Math.floor(n)` of a number below 2^53.
#[inline(always)]
fn floor(n: f64) -> i64 {
    let whole = n as i64;
    whole - i64::from(whole as f64 > n)
}

// ---- the operators of JS on any value ------------------------------------------------------------

/// `this[at]` for a number `at`.
fn element<'s>(cx: &mut Cx<'s>, this: Local<'s>, at: f64) -> JsResult<Local<'s>> {
    if cx.typed_array_element(this).is_some() {
        // (a number names no property of a TypedArray but its elements; -0 is "0")
        let is_index = at >= 0.0 && at.trunc() == at && at < MAX_LENGTH;
        return Ok(if is_index {
            cx.typed_element(this, at as u64)
        } else {
            Local::undefined()
        });
    }
    let key = cx.to_property_key(Local::number(at))?;
    cx.get_v(this, key)
}

/// `this[at] = v` for a place that [`element`] has found.
fn store<'s>(cx: &mut Cx<'s>, this: Local<'s>, at: f64, v: f64) -> JsResult<()> {
    if cx.typed_array_element(this).is_some() {
        return cx.typed_put(this, at as u64, Local::number(v));
    }
    let key = cx.to_property_key(Local::number(at))?;
    cx.put(this, key, Local::number(v))
}

/// ToNumeric of a side of an operator whose other side is a Number.
pub(super) fn numeric<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let n = cx.to_numeric(v)?;
    n.as_number().ok_or_else(|| mixed(cx))
}

/// The TypeError of an operator with a BigInt and a Number.
#[cold]
fn mixed(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("Cannot mix BigInt and other types, use explicit conversions")
}

/// `v * 2 ** shift`; with a shift of 0 there is no operator.
fn times<'s>(cx: &mut Cx<'s>, v: Local<'s>, shift: u32) -> JsResult<Local<'s>> {
    if shift == 0 {
        return Ok(v);
    }
    let n = numeric(cx, v)?;
    Ok(Local::number(n * (1u64 << shift) as f64))
}

/// `a + b`, of which at most one is a BigInt.
pub(super) fn plus<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(a), Some(b)) = (a.as_number(), b.as_number()) {
        return Ok(Local::number(a + b));
    }
    let a = cx.to_primitive(a, ToPrimitiveHint::Default)?;
    let b = cx.to_primitive(b, ToPrimitiveHint::Default)?;
    if a.is_string() || b.is_string() {
        let (a, b) = (cx.to_string(a)?, cx.to_string(b)?);
        return Ok(cx.concat_all(&[a, b])?.into());
    }
    let (a, b) = (cx.to_numeric(a)?, cx.to_numeric(b)?);
    match (a.as_number(), b.as_number()) {
        (Some(a), Some(b)) => Ok(Local::number(a + b)),
        _ => Err(mixed(cx)),
    }
}

/// `v` as a side of a bit operator.
fn bits<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    let n = numeric(cx, v)?;
    cx.to_int32(Local::number(n))
}

/// `v << 24`.
fn top_byte<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    Ok(Local::int32(bits(cx, v)? << 24))
}

/// `v | (v & 2 ** 7) * 0x1fffffe` and its like for 2 and 3 bytes: `v` with the sign of its highest bit.
fn signed<'s>(cx: &mut Cx<'s>, v: Local<'s>, size: u8) -> JsResult<Local<'s>> {
    let above = -1i32 << (8 * u32::from(size) - 1) << 1;
    let sign = bits(cx, v)? & (above >> 1) & !above;
    let all = bits(cx, v)?;
    Ok(Local::int32(if sign == 0 { all } else { all | above }))
}

/// The bytes that a function reads one after the other: `this[++offset]`.
struct Bytes<'s> {
    this: Local<'s>,
    at: f64,
}

impl<'s> Bytes<'s> {
    fn next(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        self.at += 1.0;
        element(cx, self.this, self.at)
    }

    /// `sum + this[++offset] * 2 ** a + this[++offset] * 2 ** b ..` for the `shifts` a, b, ..
    fn add(&mut self, cx: &mut Cx<'s>, mut sum: Local<'s>, shifts: &[u32]) -> JsResult<Local<'s>> {
        for &shift in shifts {
            let v = self.next(cx)?;
            sum = plus_times(cx, sum, v, shift)?;
        }
        Ok(sum)
    }
}

/// `sum + v * 2 ** shift`.
fn plus_times<'s>(
    cx: &mut Cx<'s>,
    sum: Local<'s>,
    v: Local<'s>,
    shift: u32,
) -> JsResult<Local<'s>> {
    let v = times(cx, v, shift)?;
    plus(cx, sum, v)
}

// ---- bounds --------------------------------------------------------------------------------------

/// node's `validateNumber(offset, 'offset')`.
fn place<'s>(cx: &mut Cx<'s>, offset: Local<'s>) -> JsResult<f64> {
    match offset.as_number() {
        Some(n) => Ok(n),
        None => Err(check::invalid_type(cx, "offset", &["number"], offset)),
    }
}

/// node's `boundsError(offset, this.length - size)`.
#[cold]
#[inline(never)]
fn no_room<'s>(cx: &mut Cx<'s>, this: Local<'s>, offset: f64, size: u8) -> Throw {
    let have = cx.get_v(this, "length").and_then(|n| numeric(cx, n));
    match have {
        Ok(have) => bounds_error(cx, Local::number(offset), have - f64::from(size), None),
        Err(t) => t,
    }
}

/// node's `boundsError(value, most, type)` (81-95).
#[cold]
#[inline(never)]
fn bounds_error<'s>(cx: &mut Cx<'s>, value: Local<'s>, most: f64, name: Option<&str>) -> Throw {
    let whole = match cx.to_number(value) {
        Ok(n) => n.trunc() == n,
        Err(t) => return t,
    };
    let (name, least) = match name {
        Some(name) => (name, 1),
        None => ("offset", 0),
    };
    if !value.is_number() {
        return check::invalid_type(cx, name, &["number"], value);
    }
    if !whole {
        return check::out_of_range(cx, name, "an integer", value);
    }
    if most < 0.0 {
        return check::out_of_bounds(cx, None);
    }
    match check::digits(cx, most) {
        Ok(most) => {
            let range = format!(">= {least} and <= {most}");
            check::out_of_range(cx, name, &range, value)
        }
        Err(t) => t,
    }
}

/// node's `checkBounds(buf, offset, size - 1)` (55-59).
fn check_bounds<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    offset: Local<'s>,
    size: u8,
) -> JsResult<f64> {
    let at = place(cx, offset)?;
    if element(cx, this, at)?.is_undefined()
        || element(cx, this, at + f64::from(size - 1))?.is_undefined()
    {
        return Err(no_room(cx, this, at, size));
    }
    Ok(at)
}

// ---- all steps of a read -------------------------------------------------------------------------

/// The steps of node's `readUInt32LE(buf, offset)` and of each function like it (97-173, 193-342, 362-578).
#[inline(never)]
fn read_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> JsResult<Local<'s>> {
    let at = place(cx, offset)?;
    let first = element(cx, this, at)?;
    let last = match kind.size {
        1 => first,
        size => element(cx, this, at + f64::from(size - 1))?,
    };
    if first.is_undefined() || last.is_undefined() {
        return Err(no_room(cx, this, at, kind.size));
    }
    let mut bytes = Bytes { this, at };
    match kind.of {
        Type::Float => {
            let mut raw = [0u8; 8];
            let raw = raw.get_mut(..kind.size.into()).unwrap_or_default();
            for (i, to) in (1..=kind.size).zip(raw.iter_mut()) {
                let v = match i {
                    1 => first,
                    i if i == kind.size => last,
                    _ => bytes.next(cx)?,
                };
                // (the element of a Uint8Array)
                *to = cx.to_uint32(v)? as u8;
            }
            if !kind.little {
                raw.reverse();
            }
            Ok(Local::number(match *raw {
                [a, b, c, d] => f32::from_le_bytes([a, b, c, d]).into(),
                [a, b, c, d, e, f, g, h] => f64::from_le_bytes([a, b, c, d, e, f, g, h]),
                _ => 0.0,
            }))
        }
        Type::BigUnsigned | Type::BigSigned => read_big(cx, bytes, kind, first, last, at),
        _ if kind.little => read_little(cx, bytes, kind, first, last, at),
        _ => read_great(cx, bytes, kind, first, last),
    }
}

/// `readUInt8`, `readUInt16LE` to `readUInt48LE` and `readInt8` to `readInt48LE`.
fn read_little<'s>(
    cx: &mut Cx<'s>,
    mut bytes: Bytes<'s>,
    kind: Kind,
    first: Local<'s>,
    last: Local<'s>,
    at: f64,
) -> JsResult<Local<'s>> {
    let is_signed = kind.of == Type::Signed;
    match kind.size {
        1..=3 => {
            let v = match kind.size {
                1 => first,
                2 => plus_times(cx, first, last, 8)?,
                _ => {
                    let sum = bytes.add(cx, first, &[8])?;
                    plus_times(cx, sum, last, 16)?
                }
            };
            if is_signed {
                signed(cx, v, kind.size)
            } else {
                Ok(v)
            }
        }
        4 => {
            let sum = bytes.add(cx, first, &[8, 16])?;
            if is_signed {
                let last = top_byte(cx, last)?;
                plus(cx, sum, last)
            } else {
                plus_times(cx, sum, last, 24)
            }
        }
        _ if is_signed => {
            // (the high part comes first)
            let high = if kind.size == 5 {
                signed(cx, last, 1)?
            } else {
                let v = element(cx, bytes.this, at + 4.0)?;
                let v = plus_times(cx, v, last, 8)?;
                signed(cx, v, 2)?
            };
            let high = times(cx, high, 32)?;
            let sum = plus(cx, high, first)?;
            bytes.add(cx, sum, &[8, 16, 24])
        }
        _ => {
            let sum = bytes.add(cx, first, &[8, 16, 24])?;
            let high = if kind.size == 5 {
                last
            } else {
                let v = bytes.next(cx)?;
                plus_times(cx, v, last, 8)?
            };
            plus_times(cx, sum, high, 32)
        }
    }
}

/// `readUInt16BE` to `readUInt48BE` and `readInt16BE` to `readInt48BE`.
fn read_great<'s>(
    cx: &mut Cx<'s>,
    mut bytes: Bytes<'s>,
    kind: Kind,
    first: Local<'s>,
    last: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_signed = kind.of == Type::Signed;
    let (sum, rest): (Local<'s>, &[u32]) = match kind.size {
        1 | 2 => (times(cx, first, 8 * u32::from(kind.size - 1))?, &[]),
        3 => (times(cx, first, 16)?, &[8]),
        4 if is_signed => (top_byte(cx, first)?, &[16, 8]),
        4 => (times(cx, first, 24)?, &[16, 8]),
        5 => {
            let high = if is_signed {
                signed(cx, first, 1)?
            } else {
                first
            };
            (times(cx, high, 32)?, &[24, 16, 8])
        }
        _ => {
            let high = if is_signed {
                let v = bytes.next(cx)?;
                let v = plus_times(cx, v, first, 8)?;
                signed(cx, v, 2)?
            } else {
                let v = times(cx, first, 8)?;
                bytes.add(cx, v, &[0])?
            };
            (times(cx, high, 32)?, &[24, 16, 8])
        }
    };
    if kind.size == 1 {
        return if is_signed {
            signed(cx, first, 1)
        } else {
            Ok(first)
        };
    }
    let sum = bytes.add(cx, sum, rest)?;
    let v = plus(cx, sum, last)?;
    if is_signed && kind.size < 4 {
        signed(cx, v, kind.size)
    } else {
        Ok(v)
    }
}

/// `readBigUInt64LE`, `readBigInt64LE` and their 2 like (97-173).
fn read_big<'s>(
    cx: &mut Cx<'s>,
    mut bytes: Bytes<'s>,
    kind: Kind,
    first: Local<'s>,
    last: Local<'s>,
    at: f64,
) -> JsResult<Local<'s>> {
    let is_signed = kind.of == Type::BigSigned;
    let (high, low) = if !kind.little {
        let high = if is_signed {
            top_byte(cx, first)?
        } else {
            times(cx, first, 24)?
        };
        let high = bytes.add(cx, high, &[16, 8, 0])?;
        // (node makes the BigInt of the signed high part before it reads the low one)
        let ready = if is_signed {
            Some(big(cx, high)?)
        } else {
            None
        };
        let low = bytes.next(cx)?;
        let low = times(cx, low, 24)?;
        let low = bytes.add(cx, low, &[16, 8])?;
        let low = plus(cx, low, last)?;
        let high = match ready {
            Some(high) => high,
            None => big(cx, high)?,
        };
        (high, big(cx, low)?)
    } else if is_signed {
        let mut v = element(cx, bytes.this, at + 4.0)?;
        for (i, shift) in [(5.0, 8), (6.0, 16)] {
            let next = element(cx, bytes.this, at + i)?;
            v = plus_times(cx, v, next, shift)?;
        }
        let last = top_byte(cx, last)?;
        let v = plus(cx, v, last)?;
        let high = big(cx, v)?;
        let low = bytes.add(cx, first, &[8, 16, 24])?;
        (high, big(cx, low)?)
    } else {
        let low = bytes.add(cx, first, &[8, 16, 24])?;
        let high = bytes.next(cx)?;
        let high = bytes.add(cx, high, &[8, 16])?;
        let high = plus_times(cx, high, last, 24)?;
        let low = big(cx, low)?;
        (big(cx, high)?, low)
    };
    cx.bigint_from_i128((high << 32) + low)
}

/// `BigInt(v)` of a number or a string. Not as in node: a value of 2^90 or more is a RangeError (only a
/// receiver that is no view of bytes can give one).
fn big<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i128> {
    let v = match v.as_number() {
        Some(n) => cx.number_to_bigint(n)?,
        None => cx.to_bigint(v)?,
    };
    match cx.bigint_to_i128(v) {
        Some(n) if n.unsigned_abs() < 1 << 90 => Ok(n),
        _ => Err(cx.throw_range_error("Maximum BigInt size exceeded")),
    }
}

// ---- all steps of a write ------------------------------------------------------------------------

/// The steps of node's `writeU_Int32LE(buf, value, offset, min, max)` and of each function like it (580-636,
/// 658-755, 775-856, 908-958).
#[inline(never)]
fn write_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> JsResult<Local<'s>> {
    if matches!(kind.of, Type::BigUnsigned | Type::BigSigned) {
        return write_big(cx, this, value, offset, kind);
    }
    let n = cx.to_number(value)?;
    let size = kind.size;
    if kind.of == Type::Float {
        let at = check_bounds(cx, this, offset, size)?;
        // (one NaN, as each store of the engine)
        let n = if n.is_nan() { f64::NAN } else { n };
        let (short, long) = ((n as f32).to_le_bytes(), n.to_le_bytes());
        let mut raw = if size == 4 {
            short.to_vec()
        } else {
            long.to_vec()
        };
        if !kind.little {
            raw.reverse();
        }
        for (i, byte) in (0u8..).zip(raw) {
            store(cx, this, at + f64::from(i), byte.into())?;
        }
        return Ok(Local::number(at + f64::from(size)));
    }
    let (min, max) = kind.limits();
    let is_out = n > max || n < min;
    let at = if size == 1 {
        // (one element: node looks at the offset first)
        let at = place(cx, offset)?;
        if is_out {
            return Err(out_of_values(cx, kind, Local::number(n)));
        }
        if element(cx, this, at)?.is_undefined() {
            return Err(no_room(cx, this, at, 1));
        }
        at
    } else {
        if is_out {
            return Err(out_of_values(cx, kind, Local::number(n)));
        }
        check_bounds(cx, this, offset, size)?
    };
    // The value of each byte, before the store cuts it to 8 bits: another receiver than a view of bytes shows
    // it. `value`, then `value >>> 8` ..; above 4 bytes `Math.floor(value * 2 ** -32)`, then `>>> 8` of it.
    let low = cx.to_uint32(Local::number(n))?;
    let high = (n * (1.0 / 4_294_967_296.0)).floor();
    let above = cx.to_uint32(Local::number(high))?;
    let part = |i: u8| match i {
        0 => n,
        1..=3 => f64::from(low >> (8 * u32::from(i))),
        4 => high,
        _ => f64::from(above >> 8),
    };
    for i in 0..size {
        // (big endian: the bytes above 4 first, from the front; then the low ones from the back)
        let (i, to) = if kind.little {
            (i, i)
        } else if size == 2 {
            (1 - i, i)
        } else if i < size.saturating_sub(4) {
            (size - 1 - i, i)
        } else {
            let i = i - size.saturating_sub(4);
            (i, size - 1 - i)
        };
        store(cx, this, at + f64::from(to), part(i))?;
    }
    Ok(Local::number(at + f64::from(size)))
}

/// node's `ERR_OUT_OF_RANGE` for a value that is not in the range of the kind (61-79, 742-744).
#[cold]
#[inline(never)]
fn out_of_values<'s>(cx: &mut Cx<'s>, kind: Kind, value: Local<'s>) -> Throw {
    let bits = 8 * u32::from(kind.size);
    let range = match (kind.of, kind.size) {
        (Type::BigUnsigned, _) => format!(">= 0n and < 2n ** {bits}n"),
        (Type::BigSigned, _) => {
            let bits = bits - 1;
            format!(">= -(2n ** {bits}n) and < 2n ** {bits}n")
        }
        (Type::Signed, 5..) => {
            let bits = bits - 1;
            format!(">= -(2 ** {bits}) and < 2 ** {bits}")
        }
        (_, 5..) => format!(">= 0 and < 2 ** {bits}"),
        _ => {
            let (min, max) = kind.limits();
            // (whole numbers of 32 bits)
            format!(">= {} and <= {}", min as i64, max as i64)
        }
    };
    check::out_of_range(cx, "value", &range, value)
}

/// node's `writeBigU_Int64LE(buf, value, offset, min, max)` and `writeBigU_Int64BE` (580-636). It converts an
/// object for each compare and for each half.
fn write_big<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    value: Local<'s>,
    offset: Local<'s>,
    kind: Kind,
) -> JsResult<Local<'s>> {
    let is_signed = kind.of == Type::BigSigned;
    if side(cx, value, is_signed)? > 0 || side(cx, value, is_signed)? < 0 {
        return Err(out_of_values(cx, kind, value));
    }
    let at = check_bounds(cx, this, offset, 8)?;
    for half in [0u8, 1] {
        let bits = low_bits(cx, value)?;
        let mut part = (bits >> (32 * u32::from(half))) as u32;
        for i in 0..4 {
            // (`part >> 8` is an int32)
            let v = if i == 0 {
                f64::from(part)
            } else {
                f64::from(part as i32)
            };
            let to = 4 * half + i;
            let to = if kind.little { to } else { 7 - to };
            store(cx, this, at + f64::from(to), v)?;
            part = (part as i32 >> 8) as u32;
        }
    }
    Ok(Local::number(at + 8.0))
}

/// Where `value` is, by the operators `<` and `>` of JS with a BigInt on the other side: above the range of a
/// 64-bit integer (1), below it (-1), or neither (0), as NaN and a text that is no number.
fn side<'s>(cx: &mut Cx<'s>, value: Local<'s>, is_signed: bool) -> JsResult<i32> {
    let mut v = cx.to_primitive(value, ToPrimitiveHint::Number)?;
    if v.is_string() {
        v = match cx.to_bigint(v) {
            Ok(v) => v,
            Err(t) => {
                cx.catch_exception(t)?;
                return Ok(0);
            }
        };
    }
    if cx.is_bigint(v) {
        let Some(n) = cx.bigint_to_i128(v) else {
            return Ok(if cx.bigint_to_number(v) > 0.0 { 1 } else { -1 });
        };
        let (min, max) = if is_signed {
            (i64::MIN.into(), i64::MAX.into())
        } else {
            (0, u64::MAX.into())
        };
        return Ok(i32::from(n > max) - i32::from(n < min));
    }
    let n = cx.to_number(v)?;
    // (2^63 and 2^64: the next number above the greatest value is a double, the greatest one is not)
    let (min, above) = if is_signed {
        (-9_223_372_036_854_775_808.0, 9_223_372_036_854_775_808.0)
    } else {
        (0.0, 18_446_744_073_709_551_616.0)
    };
    Ok(i32::from(n >= above) - i32::from(n < min))
}

/// The low 64 bits of `value`, a side of `&` or `>>` whose other side is a BigInt.
fn low_bits<'s>(cx: &mut Cx<'s>, value: Local<'s>) -> JsResult<u64> {
    let v = cx.to_numeric(value)?;
    if !cx.is_bigint(v) {
        return Err(mixed(cx));
    }
    let v = cx.bigint_as_uint_n(64, v)?;
    Ok(cx.bigint_to_i128(v).unwrap_or(0) as u64)
}
