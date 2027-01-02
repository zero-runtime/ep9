//! The checks of the arguments of `node:fs`: node's `lib/internal/fs/utils.js` and `lib/internal/validators.js`.
//!
//! ```text
//!  the options of a call ─► [`options`] (node's `getOptions`) ─► [`Options::read`]: one read of a name, as node's
//!                           code reads it, in node's order and as often: a Proxy or a getter of the program sees it
//!  a path ─► [`given_path`]: a string, a file URL, or bytes; no NUL ─► [`Given`] ─► `FsPath` at the call of the system
//!  flags, mode, position ─► numbers                       a wrong value ─► the error of node, with its code
//! ```
//!
//! `record` is the record of `front.rs`, the data of each function of `node:fs`.
//!
//! What a call of the system changes on the disk is there also if a check throws after it. So the call comes behind
//! each step of node that can throw or run code of the program, and a short way of ours takes only values whose steps
//! run no code: [`copied`], [`is_free`], `Steps::whole` in `front.rs`.
//!
//! The classes of the errors are those of `node/errors/`. A path of bytes that are no UTF-8 stays bytes: their
//! text is the name of another file.
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/fs.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
use std::ffi::{OsStr, OsString};
use std::time::{SystemTime, UNIX_EPOCH};

use ep9_vm::{
    Cx, ErrorKind, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr, Local, ObjectClass,
    PropertyDescriptor, Throw, ToPrimitiveHint, WellKnownSymbol,
};

use super::super::buffer::{self, Enc};
use super::super::{event_target, get, process, throw_code};
use super::{FsPath, files, front, stats};
use crate::keep::{self, Own};
use crate::web::slots;

// ---- other modules -------------------------------------------------------------------------------

/// The keep table.
pub(super) fn keep<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let [k] = slots(cx, record, front::K)?;
    match k.as_object() {
        Some(k) => Ok(k),
        None => Err(cx.throw_type_error("ep9_rt: node:fs has no keep table")),
    }
}

/// The module or internal record `name`, made at its first use.
fn module<'s>(cx: &mut Cx<'s>, record: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let k = keep(cx, record)?;
    get(cx, k, name)
}

/// The place of the class in the record of `node/buffer/mod.rs`.
const BUFFER: u64 = 3;

/// The class `Buffer` of the module, not what a program wrote to `require('buffer').Buffer`: node's files have it in a
/// constant of their own.
pub(super) fn buffer_class<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep(cx, record)?;
    get(cx, k, "node:buffer")?;
    let made = keep::mods_get(cx, k, buffer::RECORD)?;
    let [class] = slots(cx, made.unwrap_or(Local::undefined()), BUFFER)?;
    Ok(class)
}

/// `text` as a Buffer of its UTF-8 bytes, or as any bytes.
pub(super) fn new_buffer<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let k = keep(cx, record)?;
    buffer::new_buffer(cx, k, bytes)
}

// ---- errors --------------------------------------------------------------------------------------

/// Throws `new codes[code](...args)`.
fn coded<'s>(cx: &mut Cx<'s>, record: Local<'s>, code: &str, args: &[Local<'s>]) -> Throw {
    let made = (|| {
        let errors = module(cx, record, event_target::ERRORS)?;
        let codes = cx.get_v(errors, "codes")?;
        let class = cx.get_v(codes, code)?;
        match class.as_object() {
            Some(_) => cx.construct(class, args, class),
            None => Err(cx.throw_type_error("ep9_rt: node:fs found no class of an error")),
        }
    })();
    match made {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// A list of texts, for the message of an error.
fn texts<'s>(cx: &mut Cx<'s>, list: &[&str]) -> JsResult<Local<'s>> {
    let out = cx.new_array();
    for (i, text) in (0..).zip(list) {
        let text = cx.new_string(text)?;
        cx.create_data_property_index_or_throw(out, i, text)?;
    }
    Ok(out.into())
}

/// `ERR_INVALID_ARG_TYPE`: `name` must be one of `expected`.
#[cold]
pub(super) fn invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &str,
    expected: &[&str],
    v: Local<'s>,
) -> Throw {
    let parts = (|| Ok((cx.new_string(name)?, texts(cx, expected)?)))();
    match parts {
        Ok((name, expected)) => {
            let args = [name.into(), expected, v];
            coded(cx, record, "ERR_INVALID_ARG_TYPE", &args)
        }
        Err(t) => t,
    }
}

/// `ERR_INVALID_ARG_VALUE`; `reason`: what is wrong ("": "is invalid").
#[cold]
pub(super) fn invalid_arg_value<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &str,
    v: Local<'s>,
    reason: &str,
) -> Throw {
    let parts = (|| Ok((cx.new_string(name)?, cx.new_string(reason)?)))();
    match parts {
        Ok((name, _)) if reason.is_empty() => {
            coded(cx, record, "ERR_INVALID_ARG_VALUE", &[name.into(), v])
        }
        Ok((name, reason)) => {
            let args = [name.into(), v, reason.into()];
            coded(cx, record, "ERR_INVALID_ARG_VALUE", &args)
        }
        Err(t) => t,
    }
}

/// `ERR_OUT_OF_RANGE`: `name` must be `range`.
#[cold]
pub(super) fn out_of_range<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &str,
    range: &str,
    v: Local<'s>,
) -> Throw {
    let parts = (|| Ok((cx.new_string(name)?, cx.new_string(range)?)))();
    match parts {
        Ok((name, range)) => {
            let args = [name.into(), range.into(), v];
            coded(cx, record, "ERR_OUT_OF_RANGE", &args)
        }
        Err(t) => t,
    }
}

// ---- values --------------------------------------------------------------------------------------

/// `v === text`, for a text of ASCII.
pub(super) fn is_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: &str) -> JsResult<bool> {
    match v.as_string() {
        Some(s) if cx.string_len(s) == text.len() => {
            let flat = cx.flatten(s)?;
            Ok(match cx.json_units(flat) {
                JsStr::Latin1(units) => units == text.as_bytes(),
                JsStr::Utf16(units) => units.iter().copied().eq(text.bytes().map(u16::from)),
            })
        }
        _ => Ok(false),
    }
}

/// node's `isInt32` of a path or a number of a file: the number, if `v` is one. An object is asked for its number, also
/// a Buffer: code of the program can run.
#[inline]
pub(super) fn as_fd<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<i32>> {
    if let Some(n) = v.as_number() {
        let whole = n as i32;
        return Ok((f64::from(whole) == n).then_some(whole));
    }
    if v.is_string() || v.is_undefined_or_null() {
        return Ok(None);
    }
    odd_fd(cx, v)
}

/// (`value === (value | 0)` of a value that is no number)
#[cold]
#[inline(never)]
fn odd_fd<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<i32>> {
    let n = cx.to_numeric(v)?;
    if cx.is_bigint(n) {
        let msg = "Cannot mix BigInt and other types, use explicit conversions";
        return Err(cx.throw_type_error(msg));
    }
    Ok(None)
}

/// `validateBoolean`.
pub(super) fn boolean<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<bool> {
    match v.as_bool() {
        Some(b) => Ok(b),
        None => Err(invalid_arg_type(cx, record, name, &["boolean"], v)),
    }
}

/// `Number.MAX_SAFE_INTEGER`.
pub(super) const MAX_SAFE: i64 = 9_007_199_254_740_991;
pub(super) const MAX_INT32: i64 = i32::MAX as i64;
pub(super) const MIN_INT32: i64 = i32::MIN as i64;
pub(super) const MAX_UINT32: i64 = u32::MAX as i64;

/// `validateInteger`: a whole number from `min` to `max`, both safe integers.
pub(super) fn integer<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
    min: i64,
    max: i64,
) -> JsResult<i64> {
    let Some(n) = v.as_number() else {
        return Err(invalid_arg_type(cx, record, name, &["number"], v));
    };
    if !n.is_finite() || n.trunc() != n {
        return Err(out_of_range(cx, record, name, "an integer", v));
    }
    if n < min as f64 || n > max as f64 {
        let range = format!(">= {min} && <= {max}");
        return Err(out_of_range(cx, record, name, &range, v));
    }
    Ok(n as i64)
}

/// `validateObject(v, name)`.
pub(super) fn object<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<Local<'s, JsObject>> {
    match v.as_object() {
        Some(o) if !o.value().is_callable() && !cx.is_array_or_throw(v)? => Ok(o),
        _ => Err(invalid_arg_type(cx, record, name, &["Object"], v)),
    }
}

/// `validateAbortSignal`; not for undefined.
fn abort_signal<'s>(cx: &mut Cx<'s>, record: Local<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if let Some(o) = v.as_object().filter(|_| !v.is_callable())
        && cx.has_property(o, "aborted")?
    {
        return Ok(());
    }
    Err(invalid_arg_type(cx, record, name, &["AbortSignal"], v))
}

// ---- options -------------------------------------------------------------------------------------

/// The names that a function reads from its options: the place of each key in the record.
#[derive(Clone, Copy)]
pub(super) enum Name {
    Encoding,
    Signal,
    Buffer,
    Flag,
    Flush,
    Mode,
    Recursive,
    WithFileTypes,
    BigInt,
    ThrowIfNoEntry,
    ByteLength,
}
pub(super) const NAMES: [&str; 11] = [
    "encoding",
    "signal",
    "buffer",
    "flag",
    "flush",
    "mode",
    "recursive",
    "withFileTypes",
    "bigint",
    "throwIfNoEntry",
    "byteLength",
];

/// The key of `name`, made at its first use.
pub(super) fn key<'s>(cx: &mut Cx<'s>, record: Local<'s>, name: Name) -> Local<'s, JsKey> {
    let at = front::KEYS + name as u64;
    let list = record.as_array();
    let there = list.and_then(|list| cx.dense_element(list, at));
    if let Some(key) = there.and_then(|key| cx.as_key(key)) {
        return key;
    }
    let key = cx.key(NAMES.get(name as usize).copied().unwrap_or_default());
    if list.is_some() {
        front::put_slot(cx, record, at, key.value());
    }
    key
}

/// `v[name]`
pub(super) fn get_name<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: Name,
) -> JsResult<Local<'s>> {
    let key = key(cx, record, name);
    cx.get_v(v, key)
}

/// True if `Object.prototype` has no `name`: it is undefined in options that the program did not give.
pub(super) fn is_unset<'s>(cx: &mut Cx<'s>, record: Local<'s>, name: Name) -> bool {
    let o = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let key = key(cx, record, name);
    cx.reads_undefined(o, key)
}

/// The options of a call, as node's `getOptions` gives them.
#[derive(Clone, Copy)]
pub(super) enum Options<'s> {
    /// The default object of the function, a literal: a name that it does not have comes from
    /// `Object.prototype`.
    Default,
    /// The same with this encoding: the program gave a string.
    Named(Local<'s>),
    /// What a copy of an object of the program has under the names of [`COPIED`].
    Copied([Local<'s>; COPIED.len()]),
    /// `kEmptyObject`, which has no prototype.
    Empty,
    Given(Local<'s, JsObject>),
}

impl<'s> Options<'s> {
    /// `options[name]`; `None`: the value that the default object of the function has there.
    pub(super) fn read(
        &self,
        cx: &mut Cx<'s>,
        record: Local<'s>,
        name: Name,
    ) -> JsResult<Option<Local<'s>>> {
        match (self, name) {
            (Options::Given(o), _) => {
                let key = key(cx, record, name);
                cx.get(*o, key).map(Some)
            }
            (Options::Copied(values), _) => {
                let i = COPIED.iter().position(|n| *n as u64 == name as u64);
                Ok(i.and_then(|i| values.get(i)).copied())
            }
            (Options::Named(encoding), Name::Encoding) => Ok(Some(*encoding)),
            _ => Ok(None),
        }
    }

    /// `options[name]` of an option with no default.
    pub(super) fn get(
        &self,
        cx: &mut Cx<'s>,
        record: Local<'s>,
        name: Name,
    ) -> JsResult<Local<'s>> {
        if let Some(v) = self.read(cx, record, name)? {
            return Ok(v);
        }
        if matches!(self, Options::Empty) {
            return Ok(Local::undefined());
        }
        if is_unset(cx, record, name) {
            return Ok(Local::undefined());
        }
        let key = key(cx, record, name);
        let o = cx.intrinsic(IntrinsicId::ObjectPrototype);
        cx.get(o, key)
    }
}

/// node's `getOptions(v, default)`; `default` is [`Options::Default`] or [`Options::Empty`].
pub(super) fn options<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    default: Options<'s>,
) -> JsResult<Options<'s>> {
    if v.is_undefined_or_null() || v.is_callable() {
        return Ok(default);
    }
    let options = match v.as_object() {
        Some(o) => Options::Given(o),
        None if v.is_string() => Options::Named(v),
        None => {
            return Err(invalid_arg_type(
                cx,
                record,
                "options",
                &["string", "Object"],
                v,
            ));
        }
    };
    verify(cx, record, &options)?;
    Ok(options)
}

/// The checks of `getOptions`.
pub(super) fn verify<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    options: &Options<'s>,
) -> JsResult<()> {
    let first = options.get(cx, record, Name::Encoding)?;
    if !is_text(cx, first, "buffer")? {
        let encoding = options.get(cx, record, Name::Encoding)?;
        assert_encoding(cx, record, encoding)?;
    }
    if !options.get(cx, record, Name::Signal)?.is_undefined() {
        let signal = options.get(cx, record, Name::Signal)?;
        if !signal.is_undefined() {
            abort_signal(cx, record, signal, "options.signal")?;
        }
    }
    Ok(())
}

/// node's `assertEncoding`.
fn assert_encoding<'s>(cx: &mut Cx<'s>, record: Local<'s>, v: Local<'s>) -> JsResult<()> {
    if !cx.to_boolean(v) || is_text(cx, v, "utf8")? || buffer::name_enc(cx, v)?.is_some() {
        return Ok(());
    }
    Err(invalid_arg_value(
        cx,
        record,
        "encoding",
        v,
        "is invalid encoding",
    ))
}

/// node's `validateEncoding(text, encoding)` for a text of `len` units; the encoding of the write. Its binding knows
/// only names; for another value it takes UTF-8, but the check asks that value for its `length` and its text.
pub(super) fn text_encoding<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    encoding: Local<'s>,
    len: usize,
) -> JsResult<Enc> {
    if encoding.is_undefined_or_null() {
        return Ok(Enc::Utf8);
    }
    let mut enc = None;
    if encoding.is_string() {
        enc = buffer::name_enc(cx, encoding)?;
    } else {
        // (the lengths of the names; with one of 3 units it can be `hex`)
        let units = cx.get_v(encoding, "length")?.as_number();
        if units.is_some_and(|n| n.fract() == 0.0 && (3.0..=9.0).contains(&n)) {
            let name = cx.to_string(encoding)?;
            enc = buffer::name_enc(cx, name.into())?.filter(|_| units == Some(3.0));
        }
    }
    if enc == Some(Enc::Hex) && !len.is_multiple_of(2) {
        let reason = format!("is invalid for data of length {len}");
        return Err(invalid_arg_value(cx, record, "encoding", encoding, &reason));
    }
    Ok(enc.filter(|_| encoding.is_string()).unwrap_or(Enc::Utf8))
}

/// The form of a name or a path that the system gave: the option `encoding`.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Names {
    /// Its text; a byte that is no UTF-8 is U+FFFD.
    Text,
    /// A Buffer of its bytes.
    Buffer,
    /// The text of the bytes in this encoding.
    In(Enc),
}

impl Names {
    /// The form that the encoding `v` names: one that [`options`] took.
    pub(super) fn of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Names> {
        if !cx.to_boolean(v) {
            return Ok(Names::Text);
        }
        if is_text(cx, v, "buffer")? {
            return Ok(Names::Buffer);
        }
        Ok(match buffer::name_enc(cx, v)? {
            Some(Enc::Utf8) | None => Names::Text,
            Some(enc) => Names::In(enc),
        })
    }

    /// The value of the name `name` for the program.
    pub(super) fn value<'s>(
        self,
        cx: &mut Cx<'s>,
        record: Local<'s>,
        name: &std::ffi::OsStr,
    ) -> JsResult<Local<'s>> {
        match self {
            Names::Text => Ok(cx.new_string(&name.to_string_lossy())?.into()),
            Names::Buffer => new_buffer(cx, record, name.as_encoded_bytes()),
            Names::In(enc) => buffer::bytes_text(cx, name.as_encoded_bytes().to_vec(), enc),
        }
    }
}

// ---- paths ---------------------------------------------------------------------------------------

const NO_NUL: &str = "must be a string, Uint8Array, or URL without null bytes";

/// node's `isURL`: also a URL of another realm, and a text if a program gave the prototypes of all texts these names.
fn is_url<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if !v.is_object() && !v.is_string() {
        return Ok(false);
    }
    for name in ["href", "protocol"] {
        let part = cx.get_v(v, name)?;
        if !cx.to_boolean(part) {
            return Ok(false);
        }
    }
    Ok(cx.get_v(v, "auth")?.is_undefined() && cx.get_v(v, "path")?.is_undefined())
}

/// True if a text has no `href`, so that it is no URL. (An item of the record keeps the `Cx::prototype_changes` of the
/// last look.)
#[inline]
fn is_plain_text<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<bool> {
    let mut seen = [Local::undefined()];
    cx.dense_items(record, front::TEXTS, &mut seen);
    let now = cx.prototype_changes().map(|now| Local::number(now.into()));
    if now.is_some_and(|now| now.is_same_bits(&seen[0])) {
        return Ok(true);
    }
    look_at_texts(cx, record)
}

/// (see [`is_plain_text`])
#[inline(never)]
fn look_at_texts<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<bool> {
    let href = cx.key("href");
    let text = cx.intrinsic(IntrinsicId::StringPrototype);
    let above = cx.intrinsic(IntrinsicId::ObjectPrototype);
    // (its changes count from the first object below it on, and a text is none)
    cx.new_object_with_proto(text);
    let now = cx.prototype_changes();
    let is_plain = cx.get_prototype_of(text)?.is_same_bits(&above)
        && !cx.has_own_property(text, href)?
        && cx.reads_undefined(above, href);
    if let (true, Some(now), Some(record)) = (is_plain, now, record.as_array()) {
        front::put_slot(cx, record.into(), front::TEXTS, Local::number(now.into()));
    }
    Ok(is_plain)
}

/// `fileURLToPath(url)`: the function that `node:url` copies, not what a program wrote there. (Which file a call
/// changes or takes away hangs on it.)
fn file_url_to_path<'s>(cx: &mut Cx<'s>, record: Local<'s>, url: Local<'s>) -> JsResult<Local<'s>> {
    let mut f = keep::own(cx, Own::FileUrlToPath)?;
    if f.is_undefined() {
        module(cx, record, "node:url")?;
        f = keep::own(cx, Own::FileUrlToPath)?;
    }
    cx.call(f, Local::undefined(), &[url])
}

/// `toPathIfFileURL(v)`
pub(super) fn path_if_url<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    match is_url(cx, v)? {
        true => file_url_to_path(cx, record, v),
        false => Ok(v),
    }
}

/// A path argument that was checked.
pub(super) enum Given<'s> {
    Text(OsString),
    /// The bytes of a view, which node's binding reads at its call: a getter of an option that runs after the check can
    /// write the name of another file there.
    Bytes(Local<'s>),
}

impl<'s> Given<'s> {
    /// The path of the call of the system, which comes now: nothing of the program runs between the two. (A relative
    /// path belongs to the folder of the call: a getter of an option can call `process.chdir`.)
    pub(super) fn at_call(self, cx: &mut Cx<'s>) -> JsResult<FsPath> {
        let path = self.name(cx)?;
        FsPath::light(cx, path)
    }

    /// Its name now.
    pub(super) fn name(self, cx: &mut Cx<'s>) -> JsResult<OsString> {
        let view = match self {
            Given::Text(text) => return Ok(text),
            Given::Bytes(view) => view,
        };
        let mut bytes = process::chunk_bytes(cx, view)?;
        // (a NUL that came after the check ends the name: node gives the system a text of C)
        if let Some(end) = bytes.iter().position(|b| *b == 0) {
            bytes.truncate(end);
        }
        match String::from_utf8(bytes) {
            Ok(text) => Ok(text.into()),
            #[cfg(unix)]
            Err(e) => Ok(std::os::unix::ffi::OsStringExt::from_vec(e.into_bytes())),
            // (Windows has no names of bytes that are no UTF-8)
            #[cfg(not(unix))]
            Err(_) => {
                let msg = "ep9_rt: the bytes of a path on Windows must be UTF-8";
                Err(cx.throw_error(ep9_vm::ErrorKind::Error, msg))
            }
        }
    }
}

/// The path argument `v` with the name `name` (node's `getValidatedPath`), as the program gave it.
pub(super) fn given_path<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<Given<'s>> {
    let mut shown = v;
    if !v.is_string() || !is_plain_text(cx, record)? {
        if is_url(cx, v)? {
            shown = file_url_to_path(cx, record, v)?;
        } else if cx.typed_array_element(v) == Some(buffer::UINT8) {
            if cx.typed_array_length(v)?.is_none() {
                let msg =
                    "Cannot perform %TypedArray%.prototype.includes on a detached ArrayBuffer";
                return Err(cx.throw_type_error(msg));
            }
            if process::chunk_bytes(cx, v)?.contains(&0) {
                return Err(invalid_arg_value(cx, record, name, v, NO_NUL));
            }
            return Ok(Given::Bytes(v));
        } else if !v.is_string() {
            let expected = ["string", "Buffer", "URL"];
            return Err(invalid_arg_type(cx, record, name, &expected, v));
        }
    }
    let text = cx.to_rust_string(shown)?;
    if text.contains('\0') {
        return Err(invalid_arg_value(cx, record, name, shown, NO_NUL));
    }
    Ok(Given::Text(text.into()))
}

/// The path argument `v` of a sync function whose next step is the call of the system. (Else [`given_path`] first, and
/// [`Given::at_call`] at the call.)
pub(super) fn path<'s>(cx: &mut Cx<'s>, record: Local<'s>, v: Local<'s>) -> JsResult<FsPath> {
    given_path(cx, record, v, "path")?.at_call(cx)
}

/// node's `realpath`: a value of another kind is its text.
pub(super) fn realpath_argument<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<OsString> {
    if v.is_string() || is_url(cx, v)? {
        return given_path(cx, record, v, "path")?.name(cx);
    }
    // (`p += ''`, also for a Buffer)
    let text = cx.to_primitive(v, ToPrimitiveHint::Default)?;
    let text = cx.to_string(text)?;
    let is_bytes = cx.typed_array_element(v) == Some(buffer::UINT8);
    if is_bytes && cx.to_rust_string(text)?.contains('\u{fffd}') {
        // (a Buffer that is no UTF-8: its text is the name of another file, which node takes)
        return given_path(cx, record, v, "path")?.name(cx);
    }
    given_path(cx, record, text.into(), "path")?.name(cx)
}

// ---- numbers -------------------------------------------------------------------------------------

/// node's `parseFileMode(v, name, default)`: `None`: there is no default.
pub(super) fn mode<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
    default: Option<u32>,
) -> JsResult<u32> {
    let mut n = v;
    if v.is_undefined_or_null() {
        if let Some(default) = default {
            return Ok(default);
        }
        // (`value ??= def`: the error shows that)
        n = Local::undefined();
    }
    if let Some(s) = v.as_string() {
        let text = cx.to_rust_string(s)?;
        if text.is_empty() || !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            let reason = "must be a 32-bit unsigned integer or an octal string";
            return Err(invalid_arg_value(cx, record, name, v, reason));
        }
        // (`Number.parseInt(v, 8)`; a long text is a number that the check refuses and shows)
        let text = cx.new_string(&format!("0o{text}"))?;
        n = Local::number(cx.to_number(text)?);
    }
    let n = integer(cx, record, n, name, 0, MAX_UINT32)?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// The bits of the flags with the name `name`.
fn named_flags(name: &[u8]) -> Option<i32> {
    let f = &files::FLAGS;
    let (write, add) = (f.trunc | f.creat, f.append | f.creat);
    Some(match name {
        b"r" => 0,
        b"rs" | b"sr" => f.sync,
        b"r+" => f.rdwr,
        b"rs+" | b"sr+" => f.rdwr | f.sync,
        b"w" => write | f.wronly,
        b"wx" | b"xw" => write | f.wronly | f.excl,
        b"w+" => write | f.rdwr,
        b"wx+" | b"xw+" => write | f.rdwr | f.excl,
        b"a" => add | f.wronly,
        b"ax" | b"xa" => add | f.wronly | f.excl,
        b"as" | b"sa" => add | f.wronly | f.sync,
        b"a+" => add | f.rdwr,
        b"ax+" | b"xa+" => add | f.rdwr | f.excl,
        b"as+" | b"sa+" => add | f.rdwr | f.sync,
        _ => return None,
    })
}

/// node's `stringToFlags`.
pub(super) fn flags<'s>(cx: &mut Cx<'s>, record: Local<'s>, v: Local<'s>) -> JsResult<i32> {
    flags_named(cx, record, v, "flags")
}

/// node's `stringToFlags(v, name)`.
pub(super) fn flags_named<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    err_name: &str,
) -> JsResult<i32> {
    if v.is_undefined_or_null() {
        return Ok(0);
    }
    if v.is_number() {
        let n = integer(cx, record, v, err_name, MIN_INT32, MAX_INT32)?;
        return Ok(n as i32);
    }
    if let Some(s) = v.as_string()
        && cx.string_len(s) <= 3
    {
        let flat = cx.flatten(s)?;
        let mut name = [0u8; 3];
        let mut len = 0;
        while let (Some(unit), Some(to)) = (cx.code_unit_at(flat, len), name.get_mut(len)) {
            *to = u8::try_from(unit).unwrap_or(0);
            len += 1;
        }
        if let Some(bits) = name.get(..len).and_then(named_flags) {
            return Ok(bits);
        }
    }
    Err(invalid_arg_value(cx, record, err_name, v, ""))
}

/// node's `validatePosition(v, name, length)`: the place in the file; `None` for -1, the place of the file.
pub(super) fn position<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
    length: i64,
) -> JsResult<Option<u64>> {
    if v.is_number() {
        let at = integer(cx, record, v, name, -1, MAX_SAFE)?;
        return Ok(u64::try_from(at).ok());
    }
    if !cx.is_bigint(v) {
        return Err(invalid_arg_type(
            cx,
            record,
            name,
            &["integer", "bigint"],
            v,
        ));
    }
    let max = i128::from(i64::MAX) - i128::from(length);
    match cx.bigint_to_i128(v).filter(|at| (-1..=max).contains(at)) {
        Some(at) => Ok(u64::try_from(at).ok()),
        None => {
            let range = format!(">= -1 && <= {max}");
            Err(out_of_range(cx, record, name, &range, v))
        }
    }
}

/// `validateStringAfterArrayBufferView`.
pub(super) fn string_or_view<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<()> {
    if v.is_string() {
        return Ok(());
    }
    let expected = ["string", "Buffer", "TypedArray", "DataView"];
    Err(invalid_arg_type(cx, record, name, &expected, v))
}

// ---- a copy of the options -----------------------------------------------------------------------

/// node's `copyObject`: `for (const key in source) target[key] = source[key]`, with the traps in V8's order.
///
/// ```text
///  the keys first: the own keys of `source`, then those of its prototypes (V8 ends behind the first proxy, but if
///                  `source` is one); a name that came before is hidden, also by a property that is not enumerable
///  then each key:  is it still there, and enumerable? ─► its value
/// ```
pub(super) fn copy_object<'s>(cx: &mut Cx<'s>, source: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let target = cx.new_object();
    if source.is_undefined_or_null() {
        return Ok(target);
    }
    let source = cx.to_object(source)?;
    if let Some(done) = copy_plain(cx, source, target)? {
        return Ok(done);
    }
    let keys = cx.new_array();
    let seen = cx.new_collection(Local::null(), ObjectClass::Set);
    let of_proxy = cx.is_proxy(source);
    let (mut count, mut hops) = (0, 0);
    let mut o = source;
    loop {
        let is_proxy = cx.is_proxy(o);
        let own = cx.own_property_keys(o)?;
        for i in 0..cx.array_length(own).unwrap_or(0) {
            let key = cx.get_index(own, i)?;
            if key.is_symbol() || cx.collection_has(seen, ObjectClass::Set, key)? {
                continue;
            }
            let mut enumerable = true;
            if !is_proxy {
                let key = cx.to_property_key(key)?;
                match cx.get_own_property(o, key)? {
                    Some(d) => enumerable = d.enumerable == Some(true),
                    None => continue,
                }
            }
            cx.collection_set(seen, ObjectClass::Set, key, key)?;
            if enumerable {
                cx.create_data_property_index_or_throw(keys, count, key)?;
                count += 1;
            }
        }
        let above = cx.prototype_walk_step(o, &mut hops)?;
        match above.as_object() {
            Some(above) if !is_proxy || of_proxy => o = above,
            _ => break,
        }
    }
    for i in 0..count {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        if is_listed(cx, source, key)? {
            let v = cx.get(source, key)?;
            cx.put(target, key, v)?;
        }
    }
    Ok(target)
}

/// V8's `HasEnumerableProperty`: `key` of `o` or of the first prototype that has it is enumerable.
fn is_listed<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: Local<'s, JsKey>) -> JsResult<bool> {
    let (mut o, mut hops) = (o, 0);
    loop {
        if let Some(d) = cx.get_own_property(o, key)? {
            return Ok(d.enumerable == Some(true));
        }
        match cx.prototype_walk_step(o, &mut hops)?.as_object() {
            Some(above) => o = above,
            None => return Ok(false),
        }
    }
}

/// The names of [`Options::Copied`].
const COPIED: [Name; 5] = [
    Name::Encoding,
    Name::Signal,
    Name::Flag,
    Name::Flush,
    Name::Mode,
];

/// The options that [`copy_object`] of `source` would be, with no object: `source` is a plain object with a few data
/// properties, all of them enumerable, and `Object.prototype` has none of the names and nothing enumerable. No code of
/// the program runs, and what [`verify`] says about the copy is true for `source`. `None`: it is another object.
pub(super) fn copied<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    source: Local<'s, JsObject>,
) -> JsResult<Option<Options<'s>>> {
    let encoding = key(cx, record, Name::Encoding);
    let mut fields = [(encoding, Local::undefined()); 8];
    let all = cx.own_data_fields(source, &mut fields);
    let listed = cx.own_enumerable_fields(source, &mut fields);
    let Some(n) = listed.filter(|_| listed == all) else {
        // (node checks a hidden `signal` too, and its copy does not have it)
        return Ok(None);
    };
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    if !cx.get_prototype_of(source)?.is_same_bits(&proto) || !is_free(cx, record)? {
        return Ok(None);
    }
    let mut values = [Local::undefined(); COPIED.len()];
    for (k, v) in fields.iter().take(n) {
        let of_name = |name: &Name| key(cx, record, *name).is_same_bits(k);
        if let Some(value) = COPIED.iter().position(of_name) {
            if let Some(value) = values.get_mut(value) {
                *value = *v;
            }
        } else if !cx.reads_undefined(proto, *k) {
            // (`copy.__proto__ = v` does something else)
            return Ok(None);
        }
    }
    // (node looks at a signal in the object and in the copy)
    let [_, signal, ..] = values;
    Ok(signal.is_undefined().then_some(Options::Copied(values)))
}

/// True if `Object.prototype` has no name of [`COPIED`] and nothing enumerable: a copy of options has only what they
/// have. (An item of the record keeps the `Cx::prototype_changes` of the last look.)
pub(super) fn is_free<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<bool> {
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let [seen] = slots(cx, record, front::FREE)?;
    let now = cx.prototype_changes().map(|now| Local::number(now.into()));
    if now.is_some_and(|now| now.is_same_bits(&seen)) {
        return Ok(true);
    }
    for name in COPIED {
        if !is_unset(cx, record, name) {
            return Ok(false);
        }
    }
    let names = cx.own_enumerable(proto, ep9_vm::OwnKind::Keys)?;
    let is_free = names.is_some_and(|names| cx.array_length(names) == Some(0));
    if let (true, Some(now), Some(record)) = (is_free, now, record.as_array()) {
        front::put_slot(cx, record.into(), front::FREE, now);
    }
    Ok(is_free)
}

/// [`copy_object`] of a plain object with a few data properties, whose prototypes have none that is enumerable: no
/// code of the program runs. `None`: it is another object.
fn copy_plain<'s>(
    cx: &mut Cx<'s>,
    source: Local<'s, JsObject>,
    target: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let mut fields = [(cx.key("encoding"), Local::undefined()); 8];
    let Some(n) = cx.own_enumerable_fields(source, &mut fields) else {
        return Ok(None);
    };
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let above = cx.get_prototype_of(source)?;
    if !above.is_null() {
        let names = cx.own_enumerable(proto, ep9_vm::OwnKind::Keys)?;
        let none = names.is_some_and(|names| cx.array_length(names) == Some(0));
        if !above.is_same_bits(&proto) || !none {
            return Ok(None);
        }
    }
    // (a setter there would run, also for `__proto__`)
    let of_source = |(key, _): &(Local<'s, JsKey>, _)| cx.reads_undefined(proto, *key);
    if !fields.iter().take(n).all(of_source) {
        return Ok(None);
    }
    for (key, v) in fields.into_iter().take(n) {
        cx.create_data_property_or_throw(target, key, v)?;
    }
    Ok(Some(target))
}

// ---- async and secondary fs checks --------------------------------------------------------------

/// `validateFunction(v, name)`.
pub(super) fn function<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<()> {
    if v.is_callable() {
        return Ok(());
    }
    Err(invalid_arg_type(cx, record, name, &["Function"], v))
}

/// `getValidatedFd(fd)`: `-0` becomes `0`; else int32 >= 0.
pub(super) fn validated_fd<'s>(cx: &mut Cx<'s>, record: Local<'s>, v: Local<'s>) -> JsResult<i32> {
    if v.as_number() == Some(0.0) {
        return Ok(0);
    }
    let n = integer(cx, record, v, "fd", 0, MAX_INT32)?;
    Ok(n as i32)
}

/// `checkOwner(uid, gid)`: each is an integer in `-1..=2**32 - 1`. `None` for `-1`.
pub(super) fn check_owner<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    uid: Local<'s>,
    gid: Local<'s>,
) -> JsResult<(Option<u32>, Option<u32>)> {
    let u = integer(cx, record, uid, "uid", -1, MAX_UINT32)?;
    let g = integer(cx, record, gid, "gid", -1, MAX_UINT32)?;
    Ok((u32::try_from(u).ok(), u32::try_from(g).ok()))
}

/// `validateBuffer(buffer)`.
pub(super) fn validate_buffer<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<()> {
    if process::is_view(cx, v) {
        return Ok(());
    }
    let expected = ["Buffer", "TypedArray", "DataView"];
    Err(invalid_arg_type(cx, record, "buffer", &expected, v))
}

/// Reads `o.length` matching JS `for (let i = 0; i < o.length; i++)` semantics: converts via
/// `ToNumber` (throwing on Symbol/BigInt, parsing numeric strings) and rounds fractional lengths up.
pub(super) fn array_loop_len<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<u64> {
    let v = cx.get(o, "length")?;
    let n = if let Some(n) = v.as_number() {
        n
    } else {
        cx.to_number(v)?
    };
    if n.is_nan() || n <= 0.0 {
        return Ok(0);
    }
    if !n.is_finite() {
        return Ok(u64::MAX);
    }
    Ok(n.ceil() as u64)
}

/// `validateBufferArray(buffers)`: returns its length.
pub(super) fn validate_buffer_array<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<u64> {
    if !v.is_object() || !cx.is_array_or_throw(v)? {
        return Err(invalid_arg_type(
            cx,
            record,
            "buffers",
            &["ArrayBufferView[]"],
            v,
        ));
    }
    let Some(o) = v.as_object() else {
        return Err(invalid_arg_type(
            cx,
            record,
            "buffers",
            &["ArrayBufferView[]"],
            v,
        ));
    };
    let len = array_loop_len(cx, o)?;
    for i in 0..len {
        cx.poll_interrupt()?;
        let item = cx.get_index(o, i)?;
        if !process::is_view(cx, item) {
            return Err(invalid_arg_type(
                cx,
                record,
                "buffers",
                &["ArrayBufferView[]"],
                v,
            ));
        }
    }
    Ok(len)
}

/// Snapshots the elements of an array of views into a fresh array and sums their byte lengths.
pub(super) fn take_buffers<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<(Local<'s, JsArray>, f64)> {
    let Some(o) = v.as_object() else {
        return Ok((cx.new_array(), 0.0));
    };
    let len = array_loop_len(cx, o)?;
    let mut list = cx.late_array(len);
    let mut size = 0.0;
    for i in 0..len {
        cx.poll_interrupt()?;
        let view = cx.get_index(o, i)?;
        cx.put_late(&mut list, i, view)?;
        let bl = front::byte_length_of(cx, record, view)?;
        size += bl;
    }
    Ok((cx.end_late_array(list, len), size))
}

/// `validateObjectOrNull(value)`.
pub(super) fn validate_object_or_null<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<()> {
    if !v.is_undefined_or_null() {
        object(cx, record, v, "options")?;
    }
    Ok(())
}

/// Node's binding `GetValidFileMode` for `access` and `copyFile`: `0..=7`, or null/undefined -> `0`.
pub(super) fn valid_mode_0_7<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    if v.is_undefined_or_null() {
        return Ok(0);
    }
    let Some(n) = v.as_number() else {
        let msg = "mode must be int32 or null/undefined";
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            msg,
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    if (0.0..8.0).contains(&n) {
        return Ok(n as i32);
    }
    let msg = if n.is_finite() {
        "mode is out of range: >= 0 && <= 7"
    } else {
        "mode is out of range"
    };
    Err(throw_code(
        cx,
        ErrorKind::RangeError,
        msg,
        "ERR_OUT_OF_RANGE",
    ))
}

/// The link type of `fs.symlink`: `0` (file), `1` (dir), `2` (junction).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkType {
    /// `null` or `undefined` (Windows auto-detects).
    Auto,
    File,
    Dir,
    Junction,
}

impl LinkType {
    pub(super) fn flags(self) -> i32 {
        match self {
            LinkType::Dir => 1,
            LinkType::Junction => 2,
            LinkType::Auto | LinkType::File => 0,
        }
    }
}

/// `validateOneOf(type, 'type', ['dir', 'file', 'junction', null, undefined])`.
pub(super) fn validate_link_type<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<LinkType> {
    if v.is_undefined_or_null() {
        return Ok(LinkType::Auto);
    }
    if v.is_string() {
        if is_text(cx, v, "file")? {
            return Ok(LinkType::File);
        }
        if is_text(cx, v, "dir")? {
            return Ok(LinkType::Dir);
        }
        if is_text(cx, v, "junction")? {
            return Ok(LinkType::Junction);
        }
    }
    Err(invalid_arg_value(
        cx,
        record,
        "type",
        v,
        "must be one of: 'dir', 'file', 'junction', null, undefined",
    ))
}

/// node's `toUnixTimestamp(time, name = 'time')`.
pub(super) fn to_unix_timestamp<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<f64> {
    if let Some(ts) = try_unix_timestamp(cx, v)? {
        return Ok(ts);
    }
    let expected = ["Date", "Time in seconds"];
    Err(invalid_arg_type(cx, record, name, &expected, v))
}

/// Like [`to_unix_timestamp`], but stringifies `name_val` lazily only on error (matching Node's
/// `fs._toUnixTimestamp(time, name = 'time')`).
pub(super) fn to_unix_timestamp_lazy<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
    name_val: Local<'s>,
) -> JsResult<f64> {
    if let Some(ts) = try_unix_timestamp(cx, v)? {
        return Ok(ts);
    }
    let name = if name_val.is_undefined() {
        "time".to_owned()
    } else {
        cx.to_rust_string(name_val)?
    };
    let expected = ["Date", "Time in seconds"];
    Err(invalid_arg_type(cx, record, &name, &expected, v))
}

fn try_unix_timestamp<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<f64>> {
    if v.is_string() {
        let n = cx.to_number(v)?;
        if !n.is_nan() {
            return Ok(Some(n));
        }
    }
    if let Some(n) = v.as_number()
        && n.is_finite()
    {
        if n < 0.0 {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |d| (d.as_millis() as f64) / 1000.0);
            return Ok(Some(now));
        }
        return Ok(Some(n));
    }
    if cx.object_class(v) == Some(ObjectClass::Date)
        && let Some(o) = v.as_object()
    {
        let ms = cx
            .slot(o, ObjectClass::Date, 0)?
            .as_number()
            .unwrap_or(f64::NAN);
        return Ok(Some(ms / 1000.0));
    }
    Ok(None)
}

/// `validateAbortSignal(signal)` (allows `undefined`).
pub(super) fn abort_signal_opt<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    v: Local<'s>,
) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    abort_signal(cx, record, v, "options.signal")
}

/// `new AbortError(undefined, { cause: signal.reason })`.
pub(super) fn abort_error<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    signal: Local<'s>,
) -> JsResult<Local<'s>> {
    let reason = cx.get_v(signal, "reason")?;
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "cause", reason)?;
    let errors = module(cx, record, event_target::ERRORS)?;
    let ctor = cx.get_v(errors, "AbortError")?;
    cx.construct(ctor, &[Local::undefined(), opts.into()], ctor)
        .map(Into::into)
}

/// Returns `Some(AbortError)` if `signal?.aborted` is truthy.
pub(super) fn check_aborted_err<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    signal: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if signal.is_undefined_or_null() {
        return Ok(None);
    }
    let aborted = cx.get_v(signal, "aborted")?;
    if cx.to_boolean(aborted) {
        return Ok(Some(abort_error(cx, record, signal)?));
    }
    Ok(None)
}

/// Throws `AbortError` if `signal?.aborted` is truthy.
pub(super) fn throw_if_aborted<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    signal: Local<'s>,
) -> JsResult<()> {
    if let Some(err) = check_aborted_err(cx, record, signal)? {
        return Err(cx.throw(err));
    }
    Ok(())
}

/// Refuses `options.buffer !== undefined` (not yet implemented).
pub(super) fn refuse_user_buffer<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    options: &Options<'s>,
) -> JsResult<()> {
    if !options.get(cx, record, Name::Buffer)?.is_undefined() {
        let msg = "ep9_rt has no option `buffer` of readFile yet";
        return Err(cx.throw_error(ErrorKind::Error, msg));
    }
    Ok(())
}

/// node's `aggregateTwoErrors(innerError, outerError)`.
pub(super) fn aggregate_two_errors<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s>,
    outer: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(inner) && cx.to_boolean(outer) && !cx.is_strictly_equal(inner, outer) {
        let errors = cx.get_v(outer, "errors")?;
        if cx.is_array_or_throw(errors)?
            && let Some(arr) = errors.as_object()
        {
            let push = cx.get(arr, "push")?;
            cx.call(push, arr, &[inner])?;
            return Ok(outer);
        }
        let msg = cx.get_v(outer, "message")?;
        let msg_str = if msg.is_undefined() {
            None
        } else {
            Some(cx.to_string(msg)?)
        };
        let proto = cx.intrinsic(IntrinsicId::AggregateErrorPrototype);
        let err = cx.new_error_object(proto, msg_str);
        let list = cx.new_array();
        cx.create_data_property_index_or_throw(list, 0, outer)?;
        cx.create_data_property_index_or_throw(list, 1, inner)?;
        let desc = PropertyDescriptor::data(list.into(), true, false, true);
        cx.define_property_or_throw(err, "errors", desc)?;
        let code = cx.get_v(outer, "code")?;
        cx.put(err, "code", code)?;
        return Ok(err.into());
    }
    Ok(if cx.to_boolean(inner) { inner } else { outer })
}

/// node's `isCustomIterable(obj)` (`lib/internal/fs/promises.js`):
/// `isIterable(obj) && !isArrayBufferView(obj) && typeof obj !== 'string'`.
pub(super) fn is_custom_iterable<'s>(
    cx: &mut Cx<'s>,
    _record: Local<'s>,
    v: Local<'s>,
) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    let async_iter = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
    let m = cx.get_v(v, async_iter)?;
    let iterable = if m.is_callable() {
        true
    } else {
        let sync_iter = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
        cx.get_v(v, sync_iter)?.is_callable()
    };
    Ok(iterable && !process::is_view(cx, v) && !v.is_string())
}

/// node's `validateRmdirOptions(options, defaults)` (plus `force` when `with_force`).
#[derive(Clone, Copy)]
pub(super) struct RmOptions {
    pub(super) recursive: bool,
    pub(super) force: bool,
    pub(super) retry_delay: i64,
    pub(super) max_retries: i64,
}

impl RmOptions {
    pub(super) const DEFAULT_RM: RmOptions = RmOptions {
        recursive: false,
        force: false,
        retry_delay: 100,
        max_retries: 0,
    };
}

/// Validates options of `rm` or `rmdir`.
pub(super) fn validate_rm_options<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    options: Local<'s>,
    with_force: bool,
) -> JsResult<RmOptions> {
    if options.is_undefined() {
        return Ok(RmOptions::DEFAULT_RM);
    }
    let options = object(cx, record, options, "options")?;
    let all = cx.new_object();
    cx.create_data_property_or_throw(all, "recursive", Local::boolean(false))?;
    if with_force {
        cx.create_data_property_or_throw(all, "force", Local::boolean(false))?;
    }
    cx.create_data_property_or_throw(all, "retryDelay", Local::int32(100))?;
    cx.create_data_property_or_throw(all, "maxRetries", Local::int32(0))?;
    front::spread(cx, all, options)?;
    let v = cx.get(all, "recursive")?;
    let recursive = boolean(cx, record, v, "options.recursive")?;
    let v = cx.get(all, "retryDelay")?;
    let retry_delay = integer(cx, record, v, "options.retryDelay", 0, MAX_INT32)?;
    let v = cx.get(all, "maxRetries")?;
    let max_retries = integer(cx, record, v, "options.maxRetries", 0, MAX_UINT32)?;
    let force = if with_force {
        let v = cx.get(all, "force")?;
        boolean(cx, record, v, "options.force")?
    } else {
        false
    };
    Ok(RmOptions {
        recursive,
        force,
        retry_delay,
        max_retries,
    })
}

/// `readRange(buffer, offset, length, position)` for `fs.read` and `FileHandle.read`.
/// Returns `(offset, length, position)`.
pub(super) fn read_range<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    view: Local<'s>,
    offset: Local<'s>,
    length: Local<'s>,
    pos: Local<'s>,
) -> JsResult<(u64, u64, Option<u64>)> {
    let offset = if offset.is_undefined_or_null() {
        0
    } else {
        integer(cx, record, offset, "offset", 0, MAX_SAFE)?
    };
    let length = cx.to_numeric(length)?;
    if cx.is_bigint(length) {
        return Err(cx.throw_type_error(stats::MIXED));
    }
    let length = i64::from(cx.to_int32(length)?);
    let at = if pos.is_undefined_or_null() {
        None
    } else {
        position(cx, record, pos, "position", length)?
    };
    if length == 0 {
        return Ok((offset.unsigned_abs(), 0, at));
    }
    let all = front::byte_length_of(cx, record, view)?;
    if all == 0.0 {
        return Err(invalid_arg_value(
            cx,
            record,
            "buffer",
            view,
            "is empty and cannot be written",
        ));
    }
    let shown = Local::number(length as f64);
    if length < 0 {
        return Err(out_of_range(cx, record, "length", ">= 0", shown));
    }
    if (offset + length) as f64 > all {
        let range = format!("<= {}", all - offset as f64);
        return Err(out_of_range(cx, record, "length", &range, shown));
    }
    Ok((offset.unsigned_abs(), length.unsigned_abs(), at))
}

/// `writeRange(buffer, offset, length, position)` for `fs.write` and `FileHandle.write`.
pub(super) fn write_range<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    view: Local<'s>,
    offset: Local<'s>,
    mut length: Local<'s>,
    pos: Local<'s>,
) -> JsResult<(u64, u64, Option<u64>)> {
    let all = front::byte_length_of(cx, record, view)?;
    let from = if offset.is_undefined_or_null() {
        0
    } else {
        integer(cx, record, offset, "offset", 0, MAX_SAFE)?
    };
    let from_shown = Local::number(from as f64);
    if !length.is_number() {
        length = Local::number(all - from as f64);
    }
    let at = if pos.is_number() {
        super::safe_position(pos)
    } else {
        None
    };
    let rest = all - from as f64;
    if from as f64 > all {
        let range = format!("<= {all}");
        return Err(out_of_range(cx, record, "offset", &range, from_shown));
    }
    let n = length.as_number().unwrap_or(f64::NAN);
    if n > rest {
        let range = format!("<= {rest}");
        return Err(out_of_range(cx, record, "length", &range, length));
    }
    if n < 0.0 {
        return Err(out_of_range(cx, record, "length", ">= 0", length));
    }
    let count = integer(cx, record, length, "length", 0, MAX_INT32)?;
    Ok((from.unsigned_abs(), count.unsigned_abs(), at))
}

/// `writeText(data, position, encoding)` for `fs.write` and `FileHandle.write`.
/// Returns `(Buffer, position)`.
pub(super) fn write_text<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    data: Local<'s>,
    pos: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<(Local<'s>, Option<u64>)> {
    string_or_view(cx, record, data, "buffer")?;
    let len = data.as_string().map_or(0, |s| cx.string_len(s));
    let enc = text_encoding(cx, record, encoding, len)?;
    let bytes = if let Some(s) = data.as_string()
        && enc == Enc::Utf8
        && front::buffer_from_untouched(cx, record)?
    {
        let raw = buffer::utf8_bytes(cx, s)?;
        new_buffer(cx, record, &raw)?
    } else {
        let buf_cls = buffer_class(cx, record)?;
        let from = cx.get_v(buf_cls, "from")?;
        let enc_arg = if encoding.is_string() && buffer::name_enc(cx, encoding)?.is_some() {
            encoding
        } else {
            cx.key("utf8").value()
        };
        cx.call(from, buf_cls, &[data, enc_arg])?
    };
    let at = if pos.is_number() {
        super::safe_position(pos)
    } else {
        None
    };
    Ok((bytes, at))
}

// ---- warnings ------------------------------------------------------------------------------------

/// Emits `process.emitWarning(msg, kind, code)` (with `kind`/`code` optional).
pub(super) fn emit_warning<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    msg: &str,
    kind: Option<&str>,
    code: Option<&str>,
) -> JsResult<()> {
    let k = keep(cx, record)?;
    let proc_obj = get(cx, k, "node:process")?;
    let emit = cx.get_v(proc_obj, "emitWarning")?;
    let msg = cx.new_string(msg)?;
    match (kind, code) {
        (Some(kind), Some(code)) => {
            let kind = cx.new_string(kind)?;
            let code = cx.new_string(code)?;
            cx.call(emit, proc_obj, &[msg.into(), kind.into(), code.into()])?;
        }
        _ => {
            cx.call(emit, proc_obj, &[msg.into()])?;
        }
    }
    Ok(())
}

/// Emits the warning once if `prefix` ends with `'X'` (`mkdtemp`).
pub(super) fn warn_non_portable_template<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    prefix: &OsStr,
) -> JsResult<()> {
    let [warned] = slots(cx, record, front::WARN_MKDTEMP)?;
    if !warned.is_undefined() {
        return Ok(());
    }
    if prefix.as_encoded_bytes().last() == Some(&b'X') {
        emit_warning(
            cx,
            record,
            "mkdtemp() templates ending with X are not portable. For details see: https://nodejs.org/api/fs.html",
            None,
            None,
        )?;
        front::put_slot(cx, record, front::WARN_MKDTEMP, Local::boolean(true));
    }
    Ok(())
}

/// Emits `DEP0147` once for `fs.rmdir(..., { recursive: true })` unless `process.noDeprecation`.
pub(super) fn warn_recursive_rmdir<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<()> {
    let [warned] = slots(cx, record, front::WARN_RMDIR)?;
    if !warned.is_undefined() {
        return Ok(());
    }
    let k = keep(cx, record)?;
    let proc_obj = get(cx, k, "node:process")?;
    let no_dep = cx.get_v(proc_obj, "noDeprecation")?;
    if cx.to_boolean(no_dep) {
        front::put_slot(cx, record, front::WARN_RMDIR, Local::boolean(true));
        return Ok(());
    }
    emit_warning(
        cx,
        record,
        "In future versions of Node.js, fs.rmdir(path, { recursive: true }) will be removed. Use fs.rm(path, { recursive: true }) instead",
        Some("DeprecationWarning"),
        Some("DEP0147"),
    )?;
    front::put_slot(cx, record, front::WARN_RMDIR, Local::boolean(true));
    Ok(())
}

/// Emits `DEP0176` once for `fs.F_OK` / `R_OK` / `W_OK` / `X_OK` unless `process.noDeprecation`.
pub(super) fn warn_deprecated_constant<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &str,
) -> JsResult<()> {
    let [warned] = slots(cx, record, front::WARN_CONST)?;
    if !warned.is_undefined() {
        return Ok(());
    }
    let k = keep(cx, record)?;
    let proc_obj = get(cx, k, "node:process")?;
    let no_dep = cx.get_v(proc_obj, "noDeprecation")?;
    if cx.to_boolean(no_dep) {
        return Ok(());
    }
    front::put_slot(cx, record, front::WARN_CONST, Local::boolean(true));
    let msg = format!("fs.{name} is deprecated, use fs.constants.{name} instead");
    emit_warning(
        cx,
        record,
        &msg,
        Some("DeprecationWarning"),
        Some("DEP0176"),
    )
}
