//! The arguments of `node:crypto` as bytes and numbers, with node's checks (`lib/internal/crypto/util.js`), and the
//! errors of the library (`src/crypto/crypto_util.cc`).

use ep9_crypto::error::OsslError;
use ep9_vm::{Cx, ErrorKind, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use super::calls::{self, read};
use super::checks;
use crate::node::buffer::{self, Enc, check::unknown_encoding};
use crate::node::errors::validate;
use crate::node::{shared, throw_code};
use crate::web::buffer_source;

// ---- bytes ----------------------------------------------------------------------------------------

/// node's list for `getArrayBufferOrView`.
pub(super) const TEXT_OR_BYTES: [&str; 5] =
    ["string", "ArrayBuffer", "Buffer", "TypedArray", "DataView"];

/// The bytes of a view or a buffer; `None` for another value.
pub(super) fn bytes_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Vec<u8>>> {
    let Some((from, at, len)) = buffer_source(cx, v)? else {
        return Ok(None);
    };
    let mut bytes: Vec<u8> = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    cx.read_buffer_bytes(from, at, len, &mut bytes)?;
    Ok(Some(bytes))
}

/// `Buffer.from(text, encoding)`, where `buffer` is UTF-8 too.
pub(super) fn text_bytes<'s>(
    cx: &mut Cx<'s>,
    text: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Vec<u8>> {
    let Some(text) = text.as_string() else {
        return Ok(<Vec<u8>>::new());
    };
    let enc = match encoding.as_string() {
        // (`Buffer.from` takes another value than a string, or none, for UTF-8)
        None => Enc::Utf8,
        Some(name) => match buffer::name_enc(cx, encoding)? {
            Some(enc) => enc,
            None if cx.string_len(name) == 0 => Enc::Utf8,
            None if cx.to_rust_string(name)? == "buffer" => Enc::Utf8,
            None => return Err(unknown_encoding(cx, encoding)),
        },
    };
    buffer::text_bytes(cx, text, enc)
}

/// `getArrayBufferOrView(v, name, encoding)`: its bytes.
pub(super) fn bytes<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    encoding: Local<'s>,
) -> JsResult<Vec<u8>> {
    bytes_or(cx, v, name, encoding, &TEXT_OR_BYTES)
}

/// [`bytes`] with another list of types for the error.
pub(super) fn bytes_or<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: &str,
    encoding: Local<'s>,
    want: &[&str],
) -> JsResult<Vec<u8>> {
    if v.is_string() {
        return text_bytes(cx, v, encoding);
    }
    match bytes_of(cx, v)? {
        Some(bytes) => Ok(bytes),
        None => Err(checks::invalid_arg_type(cx, name, want, v)),
    }
}

/// The ArrayBuffer with `bytes`.
pub(super) fn array_buffer<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(ep9_vm::IntrinsicId::ArrayBufferPrototype);
    Ok(cx.new_array_buffer_with(proto, bytes)?.into())
}

/// The form of a result: a Buffer, or a text.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Form {
    Buffer,
    Text(Enc),
}

impl Form {
    /// `encode(buffer, encoding)` of node: no name and `buffer` are a Buffer.
    pub(super) fn of<'s>(cx: &mut Cx<'s>, encoding: Local<'s>) -> JsResult<Form> {
        if !cx.to_boolean(encoding) {
            return Ok(Form::Buffer);
        }
        if let Some(enc) = buffer::name_enc(cx, encoding)? {
            return Ok(Form::Text(enc));
        }
        match encoding.as_string() {
            Some(name) if cx.to_rust_string(name)? == "buffer" => Ok(Form::Buffer),
            _ => Err(unknown_encoding(cx, encoding)),
        }
    }

    pub(super) fn give<'s>(
        self,
        cx: &mut Cx<'s>,
        k: Local<'s, JsObject>,
        bytes: &[u8],
    ) -> JsResult<Local<'s>> {
        match self {
            Form::Buffer => buffer::new_buffer(cx, k, bytes),
            Form::Text(enc) => buffer::bytes_text(cx, bytes.to_vec(), enc),
        }
    }
}

// ---- options and numbers --------------------------------------------------------------------------

/// `getStringOption(options, key)`.
pub(super) fn string_option<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    key: &str,
) -> JsResult<Local<'s>> {
    if !cx.to_boolean(options) {
        return Ok(Local::undefined());
    }
    let v = read(cx, options, key)?;
    if !v.is_undefined_or_null() {
        checks::string(cx, v, &format!("options.{key}"))?;
    }
    Ok(v)
}

/// `validateInt32(v, name, min)`.
pub(super) fn int32<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, min: f64) -> JsResult<i32> {
    let n = validate::integer(cx, v, name.into(), (min, validate::INT32.1))?;
    Ok(n as i32)
}

/// The bytes of the BigInt `v`, which may not be below 0 (`unsignedBigIntToBuffer`).
pub(super) fn bigint_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Vec<u8>> {
    let mut words = [0u64; 0];
    let (is_negative, count) = cx.bigint_words(v, &mut words);
    if is_negative {
        return Err(checks::out_of_range(cx, name, ">= 0", v));
    }
    let mut words: Vec<u64> = vec![0; count];
    cx.bigint_words(v, &mut words);
    let bytes = words
        .iter()
        .rev()
        .flat_map(|w| w.to_be_bytes())
        .collect::<Vec<u8>>();
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    let bytes = bytes.get(zeros..).unwrap_or_default().to_vec();
    Ok(match bytes.is_empty() {
        true => <Vec<u8>>::from([0]),
        false => bytes,
    })
}

/// The BigInt of these bytes, the highest first.
pub(super) fn bytes_bigint<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<Local<'s>> {
    let words = bytes
        .rchunks(8)
        .map(|part| part.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
        .collect::<Vec<u64>>();
    cx.bigint_from_words(false, &words)
}

// ---- errors ---------------------------------------------------------------------------------------

/// The class of the errors with the code `code` (`src/node_errors.h`, `lib/internal/errors.js`).
fn kind_of(code: &str) -> ErrorKind {
    match code {
        "ERR_CRYPTO_INVALID_AUTH_TAG"
        | "ERR_CRYPTO_INVALID_COUNTER"
        | "ERR_CRYPTO_INVALID_CURVE"
        | "ERR_CRYPTO_INVALID_DIGEST"
        | "ERR_CRYPTO_INVALID_IV"
        | "ERR_CRYPTO_INVALID_JWK"
        | "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE"
        | "ERR_CRYPTO_ECDH_INVALID_FORMAT"
        | "ERR_MISSING_PASSPHRASE"
        | "ERR_INVALID_ARG_VALUE"
        | "ERR_INVALID_ARG_TYPE" => ErrorKind::TypeError,
        "ERR_CRYPTO_INVALID_KEYLEN"
        | "ERR_CRYPTO_INVALID_KEYPAIR"
        | "ERR_CRYPTO_INVALID_KEYTYPE"
        | "ERR_CRYPTO_INVALID_MESSAGELEN"
        | "ERR_CRYPTO_INVALID_SCRYPT_PARAMS"
        | "ERR_CRYPTO_INVALID_TAG_LENGTH"
        | "ERR_OUT_OF_RANGE" => ErrorKind::RangeError,
        _ => ErrorKind::Error,
    }
}

/// The error of node with the code `code`.
#[cold]
#[inline(never)]
pub(super) fn coded(cx: &mut Cx<'_>, code: &'static str, text: &str) -> Throw {
    throw_code(cx, kind_of(code), text, code)
}

/// `ERR_CRYPTO_INVALID_DIGEST`.
pub(super) fn no_digest<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> Throw {
    match cx.to_rust_string(name) {
        Ok(name) => {
            let text = format!("Invalid digest: {name}");
            coded(cx, "ERR_CRYPTO_INVALID_DIGEST", &text)
        }
        Err(t) => t,
    }
}

/// The error object of an error of the library (`Decorate`). `text`: the message if the library has none.
#[cold]
#[inline(never)]
pub(in crate::node) fn ossl_value<'s>(
    cx: &mut Cx<'s>,
    e: &OsslError,
    text: &str,
) -> JsResult<Local<'s>> {
    let message = match e.message.as_str() {
        "" => text,
        message => message,
    };
    let t = calls::error(cx, message);
    let v = cx.catch_exception(t)?;
    let Some(o) = v.as_object() else {
        return Ok(v);
    };
    for (key, text) in [
        ("library", e.library),
        ("function", e.function),
        ("reason", &e.reason),
        ("code", &e.code),
    ] {
        if !text.is_empty() {
            let text = calls::text(cx, text)?;
            // (a setter of a program may throw here, as in node)
            calls::set(cx, o, key, text)?;
        }
    }
    if !e.stack.is_empty() {
        let stack = calls::texts(cx, &mut e.stack.iter().map(String::as_str))?;
        calls::set(cx, o, "opensslErrorStack", stack.into())?;
    }
    Ok(v)
}

/// A throw of [`ossl_value`].
pub(super) fn ossl<'s>(cx: &mut Cx<'s>, e: &OsslError, text: &str) -> Throw {
    match ossl_value(cx, e, text) {
        Ok(v) => cx.throw(v),
        Err(t) => t,
    }
}

/// Why a function failed: an error of the library, or one of node with a code.
#[derive(Debug)]
pub(super) enum Fail {
    Ossl(Box<OsslError>, &'static str),
    Code(&'static str, String),
    /// An error with a text alone.
    Plain(&'static str),
    /// A DOMException: its text and its name.
    Dom(&'static str, &'static str),
}

impl Fail {
    pub(super) fn code(code: &'static str, text: impl Into<String>) -> Fail {
        Fail::Code(code, text.into())
    }

    /// `ERR_CRYPTO_OPERATION_FAILED`.
    pub(super) fn failed(text: &str) -> Fail {
        Fail::code("ERR_CRYPTO_OPERATION_FAILED", text)
    }

    pub(super) fn ossl(text: &'static str) -> impl Fn(OsslError) -> Fail {
        move |e| Fail::Ossl(Box::new(e), text)
    }

    /// An error of the library, or `ERR_CRYPTO_OPERATION_FAILED` with the text `text` if it has none.
    pub(super) fn or_failed(text: &'static str) -> impl Fn(OsslError) -> Fail {
        move |e| match e.message.is_empty() {
            true => Fail::failed(text),
            false => Fail::Ossl(Box::new(e), text),
        }
    }

    pub(super) fn throw(&self, cx: &mut Cx<'_>) -> Throw {
        match self {
            Fail::Ossl(e, text) => ossl(cx, e, text),
            Fail::Code(code, text) => coded(cx, code, text),
            Fail::Plain(text) => calls::error(cx, text),
            Fail::Dom(text, name) => dom(cx, text, name),
        }
    }

    pub(super) fn value<'s>(&self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let t = self.throw(cx);
        cx.catch_exception(t)
    }
}

/// The DOMException `name` with the text `text`.
#[cold]
#[inline(never)]
pub(super) fn dom(cx: &mut Cx<'_>, text: &str, name: &str) -> Throw {
    let made = dom_value(cx, text, name, None);
    match made {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// The DOMException `name` with the text `text` and, if there is one, a `cause`.
pub(super) fn dom_value<'s>(
    cx: &mut Cx<'s>,
    text: &str,
    name: &str,
    cause: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let k = crate::keep::of_global(cx)?;
    let e = crate::clone::new_dom_exception(cx, k, text, name)?;
    if let (Some(o), Some(cause)) = (e.as_object(), cause) {
        let own = PropertyDescriptor::data(cause, true, false, true);
        calls::define(cx, o, "cause", own)?;
    }
    Ok(e)
}

/// The DOMException `name` whose cause is the error of `t`.
#[cold]
#[inline(never)]
pub(super) fn dom_of(cx: &mut Cx<'_>, text: &str, name: &str, t: Throw) -> Throw {
    let cause = match cx.catch_exception(t) {
        Ok(cause) => cause,
        Err(t) => return t,
    };
    match dom_value(cx, text, name, Some(cause)) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

// ---- warnings -------------------------------------------------------------------------------------

/// `process.emitWarning(text, 'DeprecationWarning', code)`.
pub(super) fn warn(cx: &mut Cx<'_>, code: &str, text: &str) -> JsResult<()> {
    emit(cx, [text, "DeprecationWarning", code])
}

fn emit(cx: &mut Cx<'_>, [text, kind, code]: [&str; 3]) -> JsResult<()> {
    let g = cx.global();
    let process = read(cx, g.into(), "process")?;
    let f = read(cx, process, "emitWarning")?;
    let code = match code {
        "" => Local::undefined(),
        code => calls::text(cx, code)?,
    };
    let args = [calls::text(cx, text)?, calls::text(cx, kind)?, code];
    calls::call_as(cx, f, process, "process.emitWarning", &args)?;
    Ok(())
}

/// The warning that `The <name> <what>` is an experiment, once for each name.
pub(super) fn warn_experiment(cx: &mut Cx<'_>, name: &'static str, what: &str) -> JsResult<()> {
    if !shared(cx)?.crypto.warned.borrow_mut().insert(name) {
        return Ok(());
    }
    let text = format!("The {name} {what} is an experimental feature and might change at any time");
    emit(cx, [&text, "ExperimentalWarning", ""])
}

/// [`warn`] once for each code.
pub(super) fn warn_once(cx: &mut Cx<'_>, code: &'static str, text: &str) -> JsResult<()> {
    // (`process.emitWarning` may be a function of the program, which comes here again)
    let is_first = shared(cx)?.crypto.warned.borrow_mut().insert(code);
    if is_first {
        warn(cx, code, text)
    } else {
        Ok(())
    }
}
