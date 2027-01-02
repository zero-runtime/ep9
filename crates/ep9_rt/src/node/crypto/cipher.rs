// Ported for ep9 from Node.js lib/internal/crypto/cipher.js and src/crypto/crypto_cipher.cc (v24.22.1).

//! `createCipheriv`, `createDecipheriv` and their classes.

use std::cell::RefCell;

use ep9_crypto::cipher::{Cipher, Crypter, Fault};
use ep9_crypto::wiped::wipe_vec;
use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, Local, Throw};

use super::args::{self, Form, bytes, coded, ossl, string_option};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::hmac::{check_chunk, each_chunk};
use super::native::{self, Class, Native};
use super::{BytesAt, Item, keys};
use crate::node::buffer::{self, check::unknown_encoding};
use crate::node::errors;
use crate::node::{get, shared, throw_code};
use crate::web::buffer_source;

const FILE: &str = "node:internal/crypto/cipher";

pub(super) fn class<const ENCRYPTS: bool>(t: &mut HostTable) {
    t.file(FILE);
    let name = if ENCRYPTS { "Cipheriv" } else { "Decipheriv" };
    t.function_class(name, 4, new_cipher::<ENCRYPTS>);
    t.method("_transform", 3, transform)
        .enumerable()
        .constructs();
    t.method("_flush", 1, flush).enumerable().constructs();
    t.method("update", 3, update).enumerable().constructs();
    t.method("final", 1, end).enumerable().constructs();
    t.method("setAutoPadding", 1, set_padding)
        .enumerable()
        .constructs();
    match ENCRYPTS {
        true => t.method("getAuthTag", 0, get_tag),
        false => t.method("setAuthTag", 2, set_tag),
    }
    .enumerable()
    .constructs();
    t.method("setAAD", 2, set_aad).enumerable().constructs();
}

// ---- new Cipheriv ---------------------------------------------------------------------------------

/// `getUIntOption(options, key)`.
fn uint_option<'s>(cx: &mut Cx<'s>, options: Local<'s>, key: &str) -> JsResult<Option<usize>> {
    if !cx.to_boolean(options) {
        return Ok(None);
    }
    let v = read(cx, options, key)?;
    if v.is_undefined_or_null() {
        return Ok(None);
    }
    match v.as_number() {
        Some(n) if (0.0..=4_294_967_295.0).contains(&n) && n.trunc() == n => Ok(Some(n as usize)),
        _ => {
            let name = format!("options.{key}");
            Err(checks::invalid_arg_value(cx, &name, v, None))
        }
    }
}

/// The options `ctsMode` and `xtsStandard`, which only ciphers that are not here take.
fn check_modes<'s>(cx: &mut Cx<'s>, options: Local<'s>, cipher: &str) -> JsResult<()> {
    if options.is_undefined_or_null() {
        return Ok(());
    }
    let modes = string_option(cx, options, "ctsMode")?;
    let standard = string_option(cx, options, "xtsStandard")?;
    for (key, v, all, shown) in [
        (
            "ctsMode",
            modes,
            &["CS1", "CS2", "CS3"][..],
            "'CS1', 'CS2', 'CS3'",
        ),
        ("xtsStandard", standard, &["GB", "IEEE"], "'GB', 'IEEE'"),
    ] {
        let Some(text) = v.as_string() else {
            continue;
        };
        if !all.contains(&cx.to_rust_string(text)?.as_str()) {
            let (name, reason) = (format!("options.{key}"), format!("must be one of: {shown}"));
            return Err(checks::invalid_arg_value(cx, &name, v, Some(&reason)));
        }
        let text = match Cipher::of_name(cipher) {
            Some(_) => format!("{cipher} does not support the {key} option"),
            None => return Err(no_cipher(cx)),
        };
        return Err(coded(cx, "ERR_CRYPTO_UNSUPPORTED_OPERATION", &text));
    }
    Ok(())
}

#[cold]
fn no_cipher(cx: &mut Cx<'_>) -> Throw {
    coded(cx, "ERR_CRYPTO_UNKNOWN_CIPHER", "Unknown cipher")
}

#[cold]
fn fault(cx: &mut Cx<'_>, fault: &Fault) -> Throw {
    match fault {
        Fault::Iv => coded(cx, "ERR_CRYPTO_INVALID_IV", "Invalid initialization vector"),
        Fault::KeyLen => coded(cx, "ERR_CRYPTO_INVALID_KEYLEN", "Invalid key length"),
        Fault::Tag(text) => coded(cx, "ERR_CRYPTO_INVALID_AUTH_TAG", text),
        Fault::MessageLen => coded(
            cx,
            "ERR_CRYPTO_INVALID_MESSAGELEN",
            "Invalid message length",
        ),
        Fault::State => coded(cx, "ERR_CRYPTO_INVALID_STATE", "Invalid state"),
        Fault::PlaintextLength => throw_code(
            cx,
            ep9_vm::ErrorKind::TypeError,
            "options.plaintextLength required for CCM mode with AAD",
            "ERR_MISSING_ARGS",
        ),
        Fault::Ossl(e) => ossl(cx, e, ""),
    }
}

/// `new Cipheriv(cipher, key, iv, options)`; a call with no `new` makes one too.
fn new_cipher<'s, const ENCRYPTS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (iv, options) = (args.get(2), args.get(3));
    let name = checks::string(cx, args.get(0), "cipher")?;
    let encoding = string_option(cx, options, "encoding")?;
    let key = keys::secret(cx, data, args.get(1), encoding)?;
    let iv = match iv.is_null() {
        true => None,
        false => Some(bytes(cx, iv, "iv", Local::undefined())?),
    };
    let name = cx.to_rust_string(name)?;
    let tag_len = uint_option(cx, options, "authTagLength")?;
    check_modes(cx, options, &name)?;
    let Some(cipher) = Cipher::of_name(&name) else {
        return Err(no_cipher(cx));
    };
    let made = Crypter::new(cipher, ENCRYPTS, key.bytes(), iv.as_deref(), tag_len, &name);
    let made = made.map_err(|e| fault(cx, &e))?;
    let class = match ENCRYPTS {
        true => Class::Cipheriv,
        false => Class::Decipheriv,
    };
    let fields = [Local::null(), options];
    let o = class.object(cx, data, nt, Some(Native::Cipher(Box::new(made))), &fields)?;
    Ok(o.into())
}

/// `createCipheriv`, `createDecipheriv`.
fn create<'s, const ENCRYPTS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = new_cipher::<ENCRYPTS>(cx, Local::undefined(), args, Local::undefined())?;
    old_kind(cx, nt, o)
}

// ---- the methods ----------------------------------------------------------------------------------

/// Calls `f` with the cipher of `this`. `f` makes no error object: a setter that a program has on `Error.prototype` would
/// run while the cipher is taken out.
fn with<'s, R>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>, &mut Crypter) -> JsResult<Result<R, Fault>>,
) -> JsResult<R> {
    let mut done = None;
    if let Some(id) = native::id_of(cx, data, this)? {
        let rt = shared(cx)?;
        let mut live = rt.crypto.live.borrow_mut();
        if let Some(Native::Cipher(crypter)) = live.get(id) {
            done = Some(f(cx, crypter)?);
        }
    }
    match done {
        Some(done) => done.map_err(|e| fault(cx, &e)),
        None => Err(errors::invalid_this(cx, "Cipheriv")),
    }
}

thread_local! {
    /// The room for the input and the output of a step.
    static ROOM: RefCell<[Vec<u8>; 2]> = RefCell::default();
}

/// More bytes than these are not kept as room.
const KEPT: usize = 1 << 20;

/// A buffer with more bytes than these goes through the cipher in parts of this size, so that the copy of the input
/// stays in the cache of the processor.
const PART: u64 = 1 << 15;

/// The cipher over the large buffer `from`, which the program cannot change meanwhile.
fn step_in_parts<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    crypter: &mut Crypter,
    (buffer, start, len): BytesAt<'s>,
    input: &mut Vec<u8>,
) -> JsResult<Result<Local<'s>, Fault>> {
    let size = crypter.makes(len).unwrap_or(0);
    let v = match buffer::filled_buffer(cx, k, size, |_| Ok::<usize, Fault>(size as usize))? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let to = cx.typed_array_buffer(v)?;
    let mut block = <Vec<u8>>::new();
    let (mut at, mut made) = (0, 0);
    let mut problem = None;
    while at < len {
        let count = (len - at).min(PART);
        input.clear();
        cx.read_buffer_bytes(buffer, start + at, count, input)?;
        at += count;
        // (a cipher with blocks can need the place of one more, which the buffer does not have at its end)
        let n = if crypter.room(input.len()) == input.len() {
            cx.fill_buffer_bytes(to, made, count, |out| crypter.update(input, out))?
        } else {
            let room = crypter.room(input.len());
            if block.len() < room {
                block.resize(room, 0);
            }
            let n = crypter.update(input, &mut block);
            if let Ok(n) = n {
                let from = block.get(..n).unwrap_or_default();
                if let Err(t) =
                    cx.fill_buffer_bytes(to, made, n as u64, |out| out.copy_from_slice(from))
                {
                    if !crypter.encrypts() {
                        wipe_vec(&mut block);
                    }
                    return Err(t);
                }
            }
            n
        };
        match n {
            Ok(n) => made += n as u64,
            Err(e) => {
                problem = Some(e);
                break;
            }
        }
    }
    if !crypter.encrypts() {
        wipe_vec(&mut block);
    }
    Ok(problem.map_or(Ok(v), Err))
}

/// The cipher over `chunk`: a Buffer.
fn step<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    let [mut input, mut out] = ROOM.with_borrow_mut(std::mem::take);
    input.clear();
    let mut is_text = true;
    let large = match chunk.as_string() {
        Some(_) => None,
        None => buffer_source(cx, chunk)?.filter(|(_, _, len)| (2 * PART..1 << 30).contains(len)),
    };
    let done = match large {
        Some(_) => Ok(()),
        None => each_chunk(cx, chunk, encoding, &mut |bytes| {
            input.extend_from_slice(bytes);
        }),
    };
    let v = done.and_then(|()| {
        with(cx, data, this, |cx, crypter| {
            is_text = crypter.encrypts();
            if let Some(from) = large {
                if crypter.makes(from.2).is_some() {
                    return step_in_parts(cx, k, crypter, from, &mut input);
                }
                cx.read_buffer_bytes(from.0, from.1, from.2, &mut input)?;
            }
            let room = crypter.room(input.len());
            if room == input.len() && room != 0 {
                let len = room as u64;
                return buffer::filled_buffer(cx, k, len, |out| crypter.update(&input, out));
            }
            if out.len() < room {
                out.resize(room, 0);
            }
            let to = out.get_mut(..room).unwrap_or_default();
            match crypter.update(&input, to) {
                Ok(n) => buffer::new_buffer(cx, k, to.get(..n).unwrap_or_default()).map(Ok),
                Err(e) => Ok(Err(e)),
            }
        })
    });
    // (the text of the program is not to stay behind in the room, including spare capacity)
    if is_text {
        wipe_vec(&mut input);
    } else {
        wipe_vec(&mut out);
    }
    for room in [&mut input, &mut out] {
        if room.capacity() > KEPT {
            *room = <Vec<u8>>::new();
        }
    }
    ROOM.with_borrow_mut(|to| *to = [input, out]);
    v
}

/// The last bytes: a Buffer.
fn last<'s>(cx: &mut Cx<'s>, data: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    let mut is_decrypt = false;
    let mut bytes = with(cx, data, this, |_, crypter| {
        is_decrypt = !crypter.encrypts();
        Ok(crypter.end())
    })?;
    let res = buffer::new_buffer(cx, k, &bytes);
    if is_decrypt {
        wipe_vec(&mut bytes);
    }
    res
}

/// `getDecoder(this._decoder, encoding)`, and its method `name` with `bytes`.
fn decode<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    encoding: Local<'s>,
    name: &str,
    bytes: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut decoder = read(cx, this, "_decoder")?;
    if !cx.to_boolean(decoder) {
        let k = data.object(cx, Item::Keep)?;
        let module = get(cx, k, "node:string_decoder")?;
        let class = read(cx, module, "StringDecoder")?;
        decoder = calls::construct(cx, class, &[encoding])?;
    }
    let own = read(cx, decoder, "encoding")?;
    let (a, b) = (buffer::name_enc(cx, own)?, buffer::name_enc(cx, encoding)?);
    if a != b {
        if b.is_none() {
            return Err(unknown_encoding(cx, encoding));
        }
        let own = cx.to_rust_string(own)?;
        let reason = format!("cannot be changed from '{own}'");
        let name = "outputEncoding";
        return Err(checks::invalid_arg_value(cx, name, encoding, Some(&reason)));
    }
    let key = cx.key("_decoder");
    cx.put(this, key, decoder)?;
    let f = read(cx, decoder, name)?;
    calls::call(cx, f, decoder, &[bytes])
}

/// Whether `outputEncoding` names a text: a value that is true and not `buffer`.
fn is_text<'s>(cx: &mut Cx<'s>, encoding: Local<'s>) -> JsResult<bool> {
    if !cx.to_boolean(encoding) {
        return Ok(false);
    }
    Ok(match encoding.as_string() {
        Some(name) => cx.to_rust_string(name)? != "buffer",
        None => true,
    })
}

fn update<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (chunk, encoding, out) = (args.get(0), args.get(1), args.get(2));
    check_chunk(cx, chunk, encoding)?;
    let mut v = step(cx, data, this, chunk, encoding)?;
    if is_text(cx, out)? {
        v = decode(cx, data, this, out, "write", v)?;
    }
    old_kind(cx, nt, v)
}

fn end<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>, nt: Local<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let out = args.get(0);
    let mut v = last(cx, data, this)?;
    if is_text(cx, out)? {
        v = decode(cx, data, this, out, "end", v)?;
    }
    old_kind(cx, nt, v)
}

fn push<'s>(cx: &mut Cx<'s>, this: Local<'s>, v: Local<'s>) -> JsResult<()> {
    let f = read(cx, this, "push")?;
    calls::call_as(cx, f, this, "this.push", &[v])?;
    Ok(())
}

fn transform<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let none = Local::undefined();
    let v = step(cx, data, this, args.get(0), args.get(1))?;
    push(cx, this, v)?;
    calls::call_as(cx, args.get(2), none, "callback", &[])?;
    old_kind(cx, nt, none)
}

fn flush<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let none = Local::undefined();
    let done = last(cx, data, this).and_then(|v| push(cx, this, v));
    match done {
        Ok(()) => calls::call_as(cx, args.get(0), none, "callback", &[])?,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            calls::call_as(cx, args.get(0), none, "callback", &[e])?
        }
    };
    old_kind(cx, nt, none)
}

/// `ERR_CRYPTO_INVALID_STATE` of the function `name`.
#[cold]
fn bad_state(cx: &mut Cx<'_>, name: &str) -> Throw {
    let text = format!("Invalid state for operation {name}");
    coded(cx, "ERR_CRYPTO_INVALID_STATE", &text)
}

fn set_padding<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let is_on = cx.to_boolean(args.get(0));
    if !with(cx, data, this, |_, crypter| {
        Ok(Ok(crypter.set_padding(is_on)))
    })? {
        return Err(bad_state(cx, "setAutoPadding"));
    }
    old_kind(cx, nt, this)
}

fn get_tag<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let tag = with(cx, data, this, |_, crypter| {
        Ok(Ok(crypter.tag().map(<[u8]>::to_vec)))
    })?;
    let Some(tag) = tag else {
        return Err(bad_state(cx, "getAuthTag"));
    };
    let k = data.object(cx, Item::Keep)?;
    let v = Form::Buffer.give(cx, k, &tag)?;
    old_kind(cx, nt, v)
}

fn set_tag<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let tag = bytes(cx, args.get(0), "buffer", args.get(1))?;
    let warns = with(cx, data, this, |_, crypter| {
        Ok(Ok(crypter.warns_of_short_tag(tag.len())))
    })?;
    if warns {
        let text = "Using AES-GCM authentication tags of less than 128 bits without specifying the \
                    authTagLength option when initializing decryption is deprecated.";
        args::warn_once(cx, "DEP0182", text)?;
    }
    let done = with(cx, data, this, |_, crypter| Ok(crypter.set_tag(&tag)))?;
    if !done {
        return Err(bad_state(cx, "setAuthTag"));
    }
    old_kind(cx, nt, this)
}

fn set_aad<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let options = args.get(1);
    let encoding = string_option(cx, options, "encoding")?;
    let text_len = uint_option(cx, options, "plaintextLength")?;
    let aad = bytes(cx, args.get(0), "aadbuf", encoding)?;
    let done = with(cx, data, this, |_, crypter| {
        Ok(crypter.set_aad(&aad, text_len))
    })?;
    if !done {
        return Err(bad_state(cx, "setAAD"));
    }
    old_kind(cx, nt, this)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 2] = [
    ("createCipheriv", 4, create::<true>),
    ("createDecipheriv", 4, create::<false>),
];
