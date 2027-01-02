//! The random functions of `node:crypto`: a port of `lib/internal/crypto/random.js` of node v24.22.1 (MIT).
//! The bytes come from `random.rs`. An asynchronous form does its work in the call and answers in a later turn
//! of the event loop.

use std::time::{SystemTime, UNIX_EPOCH};

use ep9_crypto::wiped::{wipe, wipe_vec};
use ep9_vm::{Args, Cx, ErrorKind, HostForm, HostTable, JsObject, JsResult, Local, Throw};

use super::calls;
use super::checks::{self, old_kind};
use super::data::Data;
use super::{BytesAt, Item, PIECE, random};
use crate::node::{buffer, get, process::is_view, throw_code, timers::answer_later};
use crate::web::buffer_source;

pub(super) const FILE: &str = "node:internal/crypto/random";

const MOST: f64 = 2_147_483_647.0;

/// The random functions among the exports.
pub(super) fn members(t: &mut HostTable) {
    t.file(FILE);
    t.method("randomBytes", 2, random_bytes)
        .enumerable()
        .constructs();
    t.method("randomFill", 4, random_fill)
        .enumerable()
        .constructs();
    t.method("randomFillSync", 1, random_fill_sync)
        .enumerable()
        .constructs();
    t.method("randomInt", 3, random_int)
        .enumerable()
        .constructs();
    t.method("randomUUID", 1, random_uuid)
        .enumerable()
        .constructs()
        .short::<Uuid>(0);
    t.method("randomUUIDv7", 1, random_uuid_v7)
        .enumerable()
        .constructs();
}

/// The error of the random source of the system.
fn no_random(cx: &mut Cx<'_>, e: &std::io::Error) -> Throw {
    let msg = format!("The random source of the system failed: {e}");
    throw_code(cx, ErrorKind::Error, &msg, "ERR_OPERATION_FAILED")
}

/// The error of the random source as a JS value for an asynchronous callback.
fn no_random_value<'s>(cx: &mut Cx<'s>, e: &std::io::Error) -> JsResult<Local<'s>> {
    let t = no_random(cx, e);
    cx.catch_exception(t)
}

/// The answer of an asynchronous form: `callback(a, b)` in a later turn of the event loop.
fn later<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    callback: Local<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> JsResult<()> {
    answer_later(cx, k, "RANDOMBYTESREQUEST", callback, &[a, b])
}

/// Delivers an OS RNG error to an asynchronous callback in a later turn of the event loop.
fn later_err<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    callback: Local<'s>,
    e: &std::io::Error,
) -> JsResult<()> {
    let err = no_random_value(cx, e)?;
    answer_later(cx, k, "RANDOMBYTESREQUEST", callback, &[err])
}

// ---- randomBytes, randomFill ----------------------------------------------------------------------

// The bytes of an element and the length of a view are properties, which a program can replace: node reads each one
// at its place and converts the value at each use. Such a conversion can run code, which can do anything with the
// view. So its bytes are looked for after the last one ([`fill_checked`]).

/// The error of an operator between a BigInt and a Number.
fn mixed(cx: &mut Cx<'_>) -> Throw {
    let text = "Cannot mix BigInt and other types, use explicit conversions";
    calls::type_error(cx, text)
}

/// The number of `v` in `n * v` and in `v - n`.
fn operand<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let n = cx.to_numeric(v)?;
    n.as_number().ok_or_else(|| mixed(cx))
}

/// The number of `v` in `n > v` and `v > n`. (A BigInt is compared by its value: for an `n` far below 2 ** 53 the
/// nearest number does as well.)
fn compared<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        return Ok(n);
    }
    let n = cx.to_numeric(v)?;
    Ok(n.as_number().unwrap_or_else(|| cx.bigint_to_number(n)))
}

fn assert_offset<'s>(
    cx: &mut Cx<'s>,
    offset: Local<'s>,
    element: Local<'s>,
    length: Local<'s>,
) -> JsResult<f64> {
    let offset = checks::number(cx, offset, "offset")? * operand(cx, element)?;
    let length = cx.to_number(length)?;
    // (`Math.min`, which gives NaN for a NaN: the length that a program gave to a view can be no number)
    let most = if length.is_nan() {
        length
    } else {
        length.min(MOST)
    };
    if offset.is_nan() || offset > most || offset < 0.0 {
        let range = format!(">= 0 && <= {most}");
        return Err(checks::out_of_range(
            cx,
            "offset",
            &range,
            Local::number(offset),
        ));
    }
    // (node: `>>> 0`; the offset can be above 2 ** 32 if `most` is NaN)
    Ok(f64::from(cx.to_uint32(Local::number(offset))?))
}

fn assert_size<'s>(
    cx: &mut Cx<'s>,
    size: Local<'s>,
    element: Local<'s>,
    offset: f64,
    length: Local<'s>,
) -> JsResult<f64> {
    let size = checks::number(cx, size, "size")? * operand(cx, element)?;
    if size.is_nan() || size > MOST || size < 0.0 {
        let range = format!(">= 0 && <= {MOST}");
        return Err(checks::out_of_range(
            cx,
            "size",
            &range,
            Local::number(size),
        ));
    }
    if size + offset > compared(cx, length)? {
        let length = cx.to_string(length)?;
        let length = cx.to_rust_string(length)?;
        let (range, sum) = (format!("<= {length}"), Local::number(size + offset));
        return Err(checks::out_of_range(cx, "size + offset", &range, sum));
    }
    Ok(f64::from(size as u32))
}

/// Random bytes into `size` bytes of a place, from its byte `offset` on. A place that has not all of them, as that
/// of a detached buffer, and a size that is no count are an error (node ends the process there): a program that gave
/// the view other properties can bring them. An OS RNG failure is returned as `Ok(Err(e))` so sync callers throw and
/// async callers deliver it to the callback.
fn fill<'s>(
    cx: &mut Cx<'s>,
    place: BytesAt<'s>,
    offset: f64,
    size: f64,
) -> JsResult<std::io::Result<()>> {
    let (buffer, start, len) = place;
    let is_count = size >= 0.0 && size.trunc() == size;
    let (offset, size) = (offset as u64, size as u64);
    if !is_count || offset.saturating_add(size) > len {
        return Err(cx.throw_range_error("ep9_rt: a random fill past the end of the buffer"));
    }
    if !cx.is_shared_array_buffer(buffer) {
        return cx.fill_buffer_bytes(buffer, start + offset, size, random::fill);
    }
    let mut few = [0u8; 1024];
    let mut many: Vec<u8> = Vec::new();
    let use_few = size <= few.len() as u64;
    if !use_few {
        many.resize(PIECE.min(size) as usize, 0);
    }
    let mut at = 0;
    let mut outcome: JsResult<std::io::Result<()>> = Ok(Ok(()));
    while at < size {
        let piece: &mut [u8] = if use_few { &mut few } else { &mut many };
        let count = (size - at).min(piece.len() as u64);
        let part = piece.get_mut(..count as usize).unwrap_or_default();
        if let Err(e) = random::fill(part) {
            outcome = Ok(Err(e));
            break;
        }
        if let Err(t) = cx.write_buffer_bytes(buffer, start + offset + at, part) {
            outcome = Err(t);
            break;
        }
        at += count;
    }
    wipe(&mut few);
    wipe_vec(&mut many);
    outcome
}

/// `randomBytes(size, callback)`.
fn random_bytes<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let (one, most) = (Local::int32(1), Local::number(f64::INFINITY));
    let size = assert_size(cx, args.get(0), one, 0.0, most)?;
    let callback = args.get(1);
    if !callback.is_undefined() {
        checks::function(cx, callback, "callback")?;
    }
    // (node: a Buffer with an ArrayBuffer of its own)
    let made = buffer::filled_buffer(cx, k, size as u64, |bytes| {
        random::fill(bytes).map(|()| bytes.len())
    })?;
    let made = match made {
        Ok(made) => made,
        Err(e) => {
            if callback.is_undefined() {
                return Err(no_random(cx, &e));
            }
            later_err(cx, k, callback, &e)?;
            return old_kind(cx, nt, Local::undefined());
        }
    };
    if callback.is_undefined() {
        return Ok(made);
    }
    if size == 0.0 {
        calls::call(cx, callback, Local::undefined(), &[Local::null(), made])?;
    } else {
        later(cx, k, callback, Local::null(), made)?;
    }
    old_kind(cx, nt, Local::undefined())
}

/// `buf.BYTES_PER_ELEMENT || 1`, after node's check of `buf`.
fn buf_arg<'s>(cx: &mut Cx<'s>, buf: Local<'s>) -> JsResult<Local<'s>> {
    if !cx.is_array_buffer(buf) && !cx.is_shared_array_buffer(buf) && !is_view(cx, buf) {
        let want = ["ArrayBuffer", "ArrayBufferView"];
        return Err(checks::invalid_arg_type(cx, "buf", &want, buf));
    }
    let element = calls::read(cx, buf, "BYTES_PER_ELEMENT")?;
    Ok(match cx.to_boolean(element) {
        true => element,
        false => Local::int32(1),
    })
}

/// Outcome of [`fill_checked`].
enum FillOutcome {
    Empty,
    Filled,
    RngError(std::io::Error),
}

/// node's steps from the check of `offset` on: random bytes into `buf`, and whether there was room for any.
fn fill_checked<'s>(
    cx: &mut Cx<'s>,
    buf: Local<'s>,
    element: Local<'s>,
    offset: Local<'s>,
    size: Local<'s>,
) -> JsResult<FillOutcome> {
    let len = calls::read(cx, buf, "byteLength")?;
    let offset = assert_offset(cx, offset, element, len)?;
    let len = calls::read(cx, buf, "byteLength")?;
    let size = match size.is_undefined() {
        true => operand(cx, len)? - offset,
        false => assert_size(cx, size, element, offset, len)?,
    };
    if size == 0.0 {
        return Ok(FillOutcome::Empty);
    }
    // (no code of a program runs from here on)
    if let Some(place) = buffer_source(cx, buf)?
        && let Err(e) = fill(cx, place, offset, size)?
    {
        return Ok(FillOutcome::RngError(e));
    }
    Ok(FillOutcome::Filled)
}

/// `randomFillSync(buf, offset, size)`.
fn random_fill_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (buf, offset) = (args.get(0), args.get(1));
    let element = buf_arg(cx, buf)?;
    let offset = match offset.is_undefined() {
        true => Local::int32(0),
        false => offset,
    };
    if let FillOutcome::RngError(e) = fill_checked(cx, buf, element, offset, args.get(2))? {
        return Err(no_random(cx, &e));
    }
    Ok(buf)
}

/// `randomFill(buf, offset, size, callback)`.
fn random_fill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let (buf, mut offset, mut size, mut callback) =
        (args.get(0), args.get(1), args.get(2), args.get(3));
    let element = buf_arg(cx, buf)?;
    if offset.is_callable() {
        callback = offset;
        offset = Local::int32(0);
        // Size is a length here, assertSize() call turns it into a number of bytes
        size = calls::read(cx, buf, "length")?;
    } else if size.is_callable() {
        callback = size;
        let mut len = calls::read(cx, buf, "length")?;
        if len.is_undefined_or_null() {
            len = calls::read(cx, buf, "byteLength")?;
        }
        let (len, from) = (cx.to_numeric(len)?, cx.to_numeric(offset)?);
        size = match (len.as_number(), from.as_number()) {
            (Some(len), Some(from)) => Local::number(len - from),
            // (2 BigInts: the check of `offset`, which is no number, comes first)
            (None, None) => len,
            _ => return Err(mixed(cx)),
        };
    } else {
        checks::function(cx, callback, "callback")?;
    }
    match fill_checked(cx, buf, element, offset, size)? {
        FillOutcome::Filled => later(cx, k, callback, Local::null(), buf)?,
        FillOutcome::Empty => {
            calls::call(cx, callback, Local::undefined(), &[Local::null(), buf])?;
        }
        FillOutcome::RngError(e) => later_err(cx, k, callback, &e)?,
    }
    old_kind(cx, nt, Local::undefined())
}

// ---- randomInt ------------------------------------------------------------------------------------

/// The largest number of 6 bytes.
const RAND_MAX: f64 = 281_474_976_710_655.0;

/// node answers the first asynchronous call after a read of its thread pool, and the next ones from its
/// store of this many numbers on the next tick.
const STORE: i32 = 1024;

fn is_safe_integer(v: Local<'_>) -> Option<f64> {
    let n = v.as_number()?;
    (n.trunc() == n && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}

/// A random number of 6 bytes below `limit`, from parts of `N` bytes.
fn draw<const N: usize>(limit: u64) -> std::io::Result<u64> {
    loop {
        let bytes = random::take::<N>()?;
        let numbers = bytes.as_chunks::<6>().0.iter();
        let mut numbers = numbers.map(|n| n.iter().fold(0, |x, b| x << 8 | u64::from(*b)));
        if let Some(x) = numbers.find(|x| *x < limit) {
            return Ok(x);
        }
    }
}

/// `randomInt(min, max, callback)`, `randomInt(max, callback)`.
fn random_int<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, Item::Keep)?;
    let (mut min, mut max, mut callback) = (args.get(0), args.get(1), args.get(2));
    let no_min = max.is_undefined() || max.is_callable();
    if no_min {
        (callback, max, min) = (max, min, Local::int32(0));
    }
    let is_sync = callback.is_undefined();
    if !is_sync {
        checks::function(cx, callback, "callback")?;
    }
    let Some(low) = is_safe_integer(min) else {
        return Err(checks::invalid_arg_type(
            cx,
            "min",
            &["a safe integer"],
            min,
        ));
    };
    let Some(high) = is_safe_integer(max) else {
        return Err(checks::invalid_arg_type(
            cx,
            "max",
            &["a safe integer"],
            max,
        ));
    };
    if high <= low {
        // (no "-0")
        let range = format!("greater than the value of \"min\" ({})", low + 0.0);
        return Err(checks::out_of_range(cx, "max", &range, max));
    }
    let range = high - low;
    if range > RAND_MAX {
        let name = if no_min { "max" } else { "max - min" };
        let most = format!("<= {RAND_MAX}");
        return Err(checks::out_of_range(cx, name, &most, Local::number(range)));
    }
    // For (x % range) to produce an unbiased value greater than or equal to 0 and less than range, x must be
    // drawn randomly from the set of integers greater than or equal to 0 and less than randLimit.
    let (most, range) = (RAND_MAX as u64, range as u64);
    let limit = most - most % range.max(1);
    // (up to half of the numbers are too large if the range is: then 4 of them at once)
    let x = if limit < RAND_MAX as u64 / 8 * 7 {
        draw::<24>(limit)
    } else {
        draw::<6>(limit)
    };
    let x = match x {
        Ok(x) => x,
        Err(e) => {
            if is_sync {
                return Err(no_random(cx, &e));
            }
            later_err(cx, k, callback, &e)?;
            return old_kind(cx, nt, Local::undefined());
        }
    };
    let n = Local::number((x % range.max(1)) as f64 + low);
    let left = data.item(cx, Item::StoreLeft).as_int32().unwrap_or(0);
    let next = if left > 0 { left } else { STORE } - 1;
    data.put(cx, Item::StoreLeft, Local::int32(next))?;
    if is_sync {
        return old_kind(cx, nt, n);
    }
    if left > 0 {
        let process = get(cx, k, "node:process")?;
        let f = calls::read(cx, process, "nextTick")?;
        calls::call(cx, f, process, &[callback, Local::undefined(), n])?;
    } else {
        later(cx, k, callback, Local::undefined(), n)?;
    }
    old_kind(cx, nt, Local::undefined())
}

// ---- randomUUID -----------------------------------------------------------------------------------

/// `validateUUIDOptions`: returns `options.disableEntropyCache` (default `false`).
fn uuid_options<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<bool> {
    if options.is_undefined() {
        return Ok(false);
    }
    let options = checks::object(cx, options, "options")?;
    let v = calls::read(cx, options.into(), "disableEntropyCache")?;
    match v.is_undefined() {
        true => Ok(false),
        false => {
            checks::boolean(cx, v, "options.disableEntropyCache")?;
            Ok(v.as_bool() == Some(true))
        }
    }
}

/// The text of a new UUID, version 4, or version 7 with a time.
pub(super) fn uuid<'s>(
    cx: &mut Cx<'s>,
    ms: Option<u64>,
    disable_cache: bool,
) -> JsResult<Local<'s>> {
    match random::uuid(ms, disable_cache) {
        Ok(text) => Ok(cx.new_string_latin1(&text)?.into()),
        Err(e) => Err(no_random(cx, &e)),
    }
}

/// `randomUUID()` with no argument.
struct Uuid;

impl HostForm for Uuid {
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let text = random::uuid(None, false).ok()?;
        Some(cx.new_string_latin1(&text).ok()?.into())
    }
}

/// `randomUUID(options)`.
fn random_uuid<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let disable_cache = uuid_options(cx, args.get(0))?;
    let id = uuid(cx, None, disable_cache)?;
    old_kind(cx, nt, id)
}

/// `randomUUIDv7(options)`.
fn random_uuid_v7<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let disable_cache = uuid_options(cx, args.get(0))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let ms = now.map_or(0, |now| now.as_millis() as u64);
    let id = uuid(cx, Some(ms), disable_cache)?;
    old_kind(cx, nt, id)
}

// ---- crypto.getRandomValues -----------------------------------------------------------------------

/// The TypedArrays from this row of Table 71 on have elements that are no integers.
const FIRST_FLOAT: u8 = 9;

/// `getRandomValues(data)` of the object `crypto`.
pub(super) fn random_values<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    view: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_fit = cx
        .typed_array_element(view)
        .is_some_and(|e| e < FIRST_FLOAT);
    let refused = match is_fit {
        false => Some((
            "The data argument must be an integer-type TypedArray",
            "TypeMismatchError",
        )),
        true => {
            let len = calls::read(cx, view, "byteLength")?;
            (compared(cx, len)? > 65536.0).then_some((
                "The requested length exceeds 65,536 bytes",
                "QuotaExceededError",
            ))
        }
    };
    if let Some((message, name)) = refused {
        let e = crate::clone::new_dom_exception(cx, k, message, name)?;
        return Err(cx.throw(e));
    }
    let element = buf_arg(cx, view)?;
    if let FillOutcome::RngError(e) =
        fill_checked(cx, view, element, Local::int32(0), Local::undefined())?
    {
        return Err(no_random(cx, &e));
    }
    Ok(view)
}
