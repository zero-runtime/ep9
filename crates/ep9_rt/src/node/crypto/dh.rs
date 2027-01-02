// Ported for ep9 from Node.js lib/internal/crypto/diffiehellman.js and src/crypto/{crypto_dh,crypto_ec}.cc
// (v24.22.1).

//! The classes `DiffieHellman`, `DiffieHellmanGroup` and `ECDH`, and `diffieHellman()`.

use ep9_crypto::dh::{Group as DhGroup, PeerProblem};
use ep9_crypto::ec::{self, Ecdh, PrivateProblem, SecretProblem};
use ep9_crypto::error::OsslError;
use ep9_crypto::key::{Curve, KeyData, KeyKind, KeyType};
use ep9_crypto::sign;
use ep9_vm::{Args, Cx, HostTable, JsArray, JsResult, Local, PropertyDescriptor, Throw};

use super::Item;
use super::args::{Fail, Form, bytes, bytes_of, coded, int32, ossl, text_bytes, warn_once};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::jobs::{self, Cost, JobEnd, JobValue, JobWork};
use super::keys::{self, Use};
use super::native::{self, Class, Native};
use crate::node::errors::{self, validate};
use crate::node::{buffer, shared};

const FILE: &str = "node:internal/crypto/diffiehellman";

pub(super) fn class<const IS_GROUP: bool>(t: &mut HostTable) {
    t.file(FILE);
    match IS_GROUP {
        true => t.function_class("DiffieHellmanGroup", 1, new_group),
        false => t.function_class("DiffieHellman", 4, new_dh),
    }
    t.method("generateKeys", 1, generate_keys)
        .enumerable()
        .constructs()
        .named("dhGenerateKeys");
    t.method("computeSecret", 3, compute_secret)
        .enumerable()
        .constructs()
        .named("dhComputeSecret");
    t.method("getPrime", 1, get_number::<PRIME>)
        .enumerable()
        .constructs()
        .named("dhGetPrime");
    t.method("getGenerator", 1, get_number::<GENERATOR>)
        .enumerable()
        .constructs()
        .named("dhGetGenerator");
    t.method("getPublicKey", 1, get_number::<PUBLIC>)
        .enumerable()
        .constructs()
        .named("dhGetPublicKey");
    t.method("getPrivateKey", 1, get_number::<PRIVATE>)
        .enumerable()
        .constructs()
        .named("dhGetPrivateKey");
    if !IS_GROUP {
        t.method("setPublicKey", 2, set_key::<PUBLIC>)
            .enumerable()
            .constructs();
        t.method("setPrivateKey", 2, set_key::<PRIVATE>)
            .enumerable()
            .constructs();
    }
}

const PRIME: u8 = 0;
const GENERATOR: u8 = 1;
const PUBLIC: u8 = 2;
const PRIVATE: u8 = 3;

// ---- new DiffieHellman ----------------------------------------------------------------------------

/// The errors that node puts into the queue of the library itself.
fn own_error(library: &'static str, number: &str, part: &str, reason: &str) -> OsslError {
    OsslError {
        code: format!("ERR_OSSL_{part}_{reason}").into(),
        message: format!("error:{number}:{library}:OPENSSL_internal:{reason}"),
        library,
        reason: reason.into(),
        function: "OPENSSL_internal",
        stack: <Vec<String>>::new(),
    }
}

#[cold]
fn bad_generator(cx: &mut Cx<'_>) -> Throw {
    let e = own_error("Diffie-Hellman routines", "05000064", "DH", "BAD_GENERATOR");
    ossl(cx, &e, "Invalid generator")
}

/// The object of a group, with its `verifyError`.
fn object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    nt: Local<'s>,
    class: Class,
    group: DhGroup,
) -> JsResult<Local<'s>> {
    let Some(code) = group.check() else {
        let text = "Checking DH parameters failed";
        return Err(coded(cx, "ERR_CRYPTO_OPERATION_FAILED", text));
    };
    let o = class.object(cx, data, nt, Some(Native::Group(Box::new(group))), &[])?;
    let own = PropertyDescriptor::data(Local::int32(code), false, true, false);
    calls::define(cx, o, "verifyError", own)?;
    Ok(o.into())
}

/// `new DiffieHellman(sizeOrKey, keyEncoding, generator, genEncoding)`.
fn new_dh<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    const WANT: [&str; 6] = [
        "number",
        "string",
        "ArrayBuffer",
        "Buffer",
        "TypedArray",
        "DataView",
    ];
    let data = Data::of(cx, &args)?;
    let none = Local::undefined();
    let size = args.get(0);
    let (mut encoding, mut g, mut g_encoding) = (args.get(1), args.get(2), args.get(3));
    let mut bits = None;
    let mut prime = None;
    if size.as_number().is_some() {
        bits = Some(int32(cx, size, "sizeOrKey", f64::from(i32::MIN))?);
    } else if !size.is_string() {
        prime = bytes_of(cx, size)?;
        if prime.is_none() {
            return Err(checks::invalid_arg_type(cx, "sizeOrKey", &WANT, size));
        }
    }
    if cx.to_boolean(encoding) && buffer::name_enc(cx, encoding)?.is_none() {
        let is_buffer = match encoding.as_string() {
            Some(text) => cx.to_rust_string(text)? == "buffer",
            None => false,
        };
        if !is_buffer {
            (encoding, g, g_encoding) = (none, encoding, g);
        }
    }
    if size.is_string() {
        prime = Some(text_bytes(cx, size, encoding)?);
    }
    // The generator: a number, or the bytes of one.
    let mut g_bytes: Vec<u8> = Vec::new();
    let mut g_number = None;
    if !cx.to_boolean(g) {
        g_number = Some(2);
    } else if g.as_number().is_some() {
        g_number = Some(int32(cx, g, "generator", f64::from(i32::MIN))?);
    } else if g.is_string() {
        g_bytes = text_bytes(cx, g, g_encoding)?;
    } else {
        match bytes_of(cx, g)? {
            Some(bytes) => g_bytes = bytes,
            None => return Err(checks::invalid_arg_type(cx, "generator", &WANT, g)),
        }
    }
    let bad = |cx: &mut Cx<'s>, text: &str| coded(cx, "ERR_INVALID_ARG_VALUE", text);
    let group = if let Some(bits) = bits {
        if bits < 2 {
            let e = own_error("bignum routines", "03000066", "BN", "BITS_TOO_SMALL");
            return Err(ossl(cx, &e, "Invalid prime length"));
        }
        let Some(g) = g_number else {
            return Err(crate::node::throw_code(
                cx,
                ep9_vm::ErrorKind::TypeError,
                "Second argument must be an int32",
                "ERR_INVALID_ARG_TYPE",
            ));
        };
        if g < 2 {
            return Err(bad_generator(cx));
        }
        DhGroup::generate(bits.unsigned_abs(), g.unsigned_abs())
    } else {
        if let Some(g) = g_number {
            if g < 2 {
                return Err(bad_generator(cx));
            }
            g_bytes = g.to_be_bytes().to_vec();
        }
        let zeros = g_bytes.iter().take_while(|b| **b == 0).count();
        if matches!(g_bytes.get(zeros..), None | Some([] | [1])) {
            return Err(bad_generator(cx));
        }
        DhGroup::new(&prime.unwrap_or_default(), &g_bytes)
    };
    match group {
        Some(group) => object(cx, data, nt, Class::DiffieHellman, group),
        None => Err(bad(cx, "Invalid DH parameters")),
    }
}

/// `new DiffieHellmanGroup(name)`.
fn new_group<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let Some(name) = args.get(0).as_string() else {
        return Err(crate::node::throw_code(
            cx,
            ep9_vm::ErrorKind::TypeError,
            "Group name must be a string",
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    let name = cx.to_rust_string(name)?;
    match DhGroup::named(&name) {
        Some(group) => object(cx, data, nt, Class::DiffieHellmanGroup, group),
        None => Err(coded(cx, "ERR_CRYPTO_UNKNOWN_DH_GROUP", "Unknown DH group")),
    }
}

fn create_dh<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = new_dh(cx, this, args, Local::undefined())?;
    old_kind(cx, nt, o)
}

fn create_group<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = new_group(cx, this, args, Local::undefined())?;
    old_kind(cx, nt, o)
}

fn create_ecdh<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = new_ecdh(cx, this, args, Local::undefined())?;
    old_kind(cx, nt, o)
}

// ---- the methods of a group -----------------------------------------------------------------------

/// Calls `f` with the part of `this`.
fn with<'s, R>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>, &mut Native) -> JsResult<R>,
) -> JsResult<R> {
    if let Some(id) = native::id_of(cx, data, this)? {
        let rt = shared(cx)?;
        let mut live = rt.crypto.live.borrow_mut();
        if let Some(native @ (Native::Group(_) | Native::Ecdh(_))) = live.get(id) {
            return f(cx, native);
        }
    }
    Err(errors::invalid_this(cx, "DiffieHellman"))
}

/// The bytes in the encoding of the argument `encoding`.
fn encode<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    bytes: &[u8],
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = data.object(cx, Item::Keep)?;
    Form::of(cx, encoding)?.give(cx, k, bytes)
}

fn failed(cx: &mut Cx<'_>, text: &str) -> Throw {
    coded(cx, "ERR_CRYPTO_OPERATION_FAILED", text)
}

fn generate_keys<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let key = with(cx, data, this, |cx, native| {
        let key = match native {
            Native::Group(group) => group.generate_keys(),
            _ => None,
        };
        key.ok_or_else(|| failed(cx, "Key generation failed"))
    })?;
    let v = encode(cx, data, &key, args.get(0))?;
    old_kind(cx, nt, v)
}

fn compute_secret<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let peer = bytes(cx, args.get(0), "key", args.get(1))?;
    let secret = with(cx, data, this, |cx, native| match native {
        Native::Ecdh(pair) => pair.secret(&peer).map_err(|e| match e {
            SecretProblem::Pair => bad_pair(cx),
            SecretProblem::Peer => {
                let text = "Public key is not valid for specified curve";
                coded(cx, "ERR_CRYPTO_ECDH_INVALID_PUBLIC_KEY", text)
            }
            SecretProblem::Failed => failed(cx, "Failed to compute ECDH key"),
        }),
        Native::Group(group) => {
            group.check_peer(&peer).map_err(|e| {
                let (code, text) = match e {
                    PeerProblem::Failed => {
                        ("ERR_CRYPTO_INVALID_KEYTYPE", "Unspecified validation error")
                    }
                    PeerProblem::TooSmall => {
                        ("ERR_CRYPTO_INVALID_KEYLEN", "Supplied key is too small")
                    }
                    PeerProblem::TooLarge => {
                        ("ERR_CRYPTO_INVALID_KEYLEN", "Supplied key is too large")
                    }
                    PeerProblem::Invalid => {
                        ("ERR_CRYPTO_INVALID_KEYTYPE", "Supplied key is invalid")
                    }
                };
                coded(cx, code, text)
            })?;
            let secret = group.secret(&peer);
            secret.ok_or_else(|| failed(cx, "Failed to compute shared secret"))
        }
        _ => Err(failed(cx, "Failed to compute shared secret")),
    })?;
    let v = encode(cx, data, &secret, args.get(2))?;
    old_kind(cx, nt, v)
}

/// `getPrime`, `getGenerator`, `getPublicKey`, `getPrivateKey` of a group, and `getPrivateKey` of a pair.
fn get_number<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let bytes = with(cx, data, this, |cx, native| {
        let group = match native {
            Native::Group(group) => group,
            Native::Ecdh(pair) => {
                let key = pair.private_key();
                return key.ok_or_else(|| failed(cx, "Failed to get ECDH private key"));
            }
            _ => return Err(failed(cx, "")),
        };
        let (bytes, text) = match WHICH {
            PRIME => (group.prime(), "p is null"),
            GENERATOR => (group.generator(), "g is null"),
            PUBLIC => (
                group.public_key(),
                "No public key - did you forget to generate one?",
            ),
            _ => (
                group.private_key(),
                "No private key - did you forget to generate one?",
            ),
        };
        bytes.ok_or_else(|| coded(cx, "ERR_CRYPTO_INVALID_STATE", text))
    })?;
    let v = encode(cx, data, &bytes, args.get(0))?;
    old_kind(cx, nt, v)
}

/// `setPublicKey` and `setPrivateKey`, of a group and of a pair.
fn set_key<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let key = ep9_crypto::wiped::Wiped::from(bytes(cx, args.get(0), "key", args.get(1))?);
    with(cx, data, this, |cx, native| {
        let (is_done, text) = match (native, WHICH) {
            (Native::Group(group), PUBLIC) => (group.set_public_key(&key), "Invalid public key"),
            (Native::Group(group), _) => (group.set_private_key(&key), "Invalid private key"),
            (Native::Ecdh(pair), PUBLIC) => {
                let text = "Failed to convert Buffer to EC_POINT";
                return match pair.set_public(&key) {
                    true => Ok(()),
                    false => Err(failed(cx, text)),
                };
            }
            (Native::Ecdh(pair), _) => {
                return pair.set_private(&key).map_err(|e| match e {
                    PrivateProblem::NotValid => coded(
                        cx,
                        "ERR_CRYPTO_INVALID_KEYTYPE",
                        "Private key is not valid for specified curve.",
                    ),
                    PrivateProblem::Failed => failed(cx, "Failed to convert Buffer to BN"),
                });
            }
            _ => (false, ""),
        };
        match is_done {
            true => Ok(()),
            false => Err(coded(cx, "ERR_INVALID_ARG_VALUE", text)),
        }
    })?;
    old_kind(cx, nt, this)
}

// ---- ECDH -----------------------------------------------------------------------------------------

pub(super) fn ecdh_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("ECDH", 1, new_ecdh);
    t.method("computeSecret", 3, compute_secret)
        .enumerable()
        .constructs()
        .named("dhComputeSecret");
    t.method("setPrivateKey", 2, set_key::<PRIVATE>)
        .enumerable()
        .constructs();
    t.method("setPublicKey", 2, set_ecdh_public)
        .enumerable()
        .constructs();
    t.method("getPrivateKey", 1, get_number::<PRIVATE>)
        .enumerable()
        .constructs()
        .named("dhGetPrivateKey");
    t.method("generateKeys", 2, generate_pair)
        .enumerable()
        .constructs();
    t.method("getPublicKey", 2, get_point)
        .enumerable()
        .constructs();
    t.on_class();
    t.method("convertKey", 5, convert_key)
        .enumerable()
        .constructs();
}

#[cold]
fn bad_pair(cx: &mut Cx<'_>) -> Throw {
    coded(cx, "ERR_CRYPTO_INVALID_KEYPAIR", "Invalid key pair")
}

fn curve_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Curve> {
    let name = checks::string(cx, v, "curve")?;
    let name = cx.to_rust_string(name)?;
    match Curve::of_short_name(&name) {
        Some(curve) => Ok(curve),
        None => Err(coded(
            cx,
            "ERR_CRYPTO_INVALID_CURVE",
            "Invalid EC curve name",
        )),
    }
}

fn new_ecdh<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let curve = curve_of(cx, args.get(0))?;
    let Some(pair) = Ecdh::new(curve) else {
        return Err(failed(cx, "Failed to create key using named curve"));
    };
    let native = Some(Native::Ecdh(Box::new(pair)));
    let o = Class::Ecdh.object(cx, data, nt, native, &[Local::undefined()])?;
    Ok(o.into())
}

/// `getFormat(format)`: the number of the form of a point.
fn form_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u32> {
    if !cx.to_boolean(v) {
        return Ok(4);
    }
    let text = cx.to_rust_string(v)?;
    match text.as_str() {
        "compressed" if v.is_string() => Ok(2),
        "hybrid" if v.is_string() => Ok(6),
        "uncompressed" if v.is_string() => Ok(4),
        _ => {
            let text = format!("Invalid ECDH format: {text}");
            Err(coded(cx, "ERR_CRYPTO_ECDH_INVALID_FORMAT", &text))
        }
    }
}

fn generate_pair<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    with(cx, data, this, |cx, native| {
        let is_done = match native {
            Native::Ecdh(pair) => pair.generate(),
            _ => false,
        };
        match is_done {
            true => Ok(()),
            false => Err(failed(cx, "Failed to generate key")),
        }
    })?;
    let f = read(cx, this, "getPublicKey")?;
    let list = [args.get(0), args.get(1)];
    let v = calls::call_as(cx, f, this, "this.getPublicKey", &list)?;
    old_kind(cx, nt, v)
}

fn get_point<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let form = form_of(cx, args.get(1))?;
    let key = with(cx, data, this, |cx, native| {
        let key = match native {
            Native::Ecdh(pair) => pair.public_key(form),
            _ => None,
        };
        key.ok_or_else(|| failed(cx, "Failed to get ECDH public key"))
    })?;
    let v = encode(cx, data, &key, args.get(0))?;
    old_kind(cx, nt, v)
}

fn set_ecdh_public<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    warn_once(cx, "DEP0031", "ecdh.setPublicKey() is deprecated.")?;
    set_key::<PUBLIC>(cx, this, args, nt)
}

/// `ECDH.convertKey(key, curve, inEnc, outEnc, format)`.
fn convert_key<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    checks::string(cx, args.get(1), "curve")?;
    let key = bytes(cx, args.get(0), "key", args.get(2))?;
    let form = form_of(cx, args.get(4))?;
    if key.is_empty() {
        let v = calls::text(cx, "")?;
        return old_kind(cx, nt, v);
    }
    let curve = curve_of(cx, args.get(1))?;
    let Some(out) = ec::convert(curve, &key, form) else {
        return Err(failed(cx, "Failed to convert Buffer to EC_POINT"));
    };
    let v = encode(cx, data, &out, args.get(3))?;
    old_kind(cx, nt, v)
}

// ---- diffieHellman --------------------------------------------------------------------------------

/// The work of `diffieHellman(privateKey, publicKey)`.
pub(super) fn secret_work(
    private: std::sync::Arc<KeyData>,
    public: std::sync::Arc<KeyData>,
) -> JobWork {
    Box::new(move || {
        sign::derive(&private, &public)
            .map(JobValue::Hidden)
            .map_err(Fail::or_failed("Deriving bits failed"))
    })
}

fn give<'s>(cx: &mut Cx<'s>, data: Data<'s>, out: JobValue) -> JsResult<Local<'s>> {
    let JobValue::Hidden(bytes) = out else {
        return Ok(Local::undefined());
    };
    let k = data.object(cx, Item::Keep)?;
    buffer::new_buffer(cx, k, &bytes)
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    kept: Local<'s, JsArray>,
    done: JobEnd,
) -> JsResult<()> {
    jobs::to_callback(cx, kept, done, |cx, out| give(cx, data, out))
}

/// `diffieHellman(options, callback)`.
fn diffie_hellman<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (options, callback) = (args.get(0), args.get(1));
    let options = checks::object(cx, options, "options")?.into();
    if !callback.is_undefined() {
        validate::function(cx, callback, "callback".into())?;
    }
    let private_v = read(cx, options, "privateKey")?;
    let public_v = read(cx, options, "publicKey")?;
    for (v, name) in [
        (private_v, "options.privateKey"),
        (public_v, "options.publicKey"),
    ] {
        if v.is_undefined() {
            return Err(checks::invalid_arg_value(cx, name, v, None));
        }
    }
    let private = keys::of_key_object(cx, data, private_v)?;
    let public = keys::of_key_object(cx, data, public_v)?;
    if let (Some(private), Some(public)) = (private, public)
        && private.is_private()
        && public.kind() != KeyKind::Secret
    {
        let (a, b) = (private.key_type(), public.key_type());
        let can = [KeyType::Dh, KeyType::Ec, KeyType::X25519];
        if a != b || !a.is_some_and(|kind| can.contains(&kind)) {
            let name = |kind: Option<KeyType>| kind.map_or("undefined", KeyType::name);
            let text = format!(
                "Incompatible key types for Diffie-Hellman: {} and {}",
                name(a),
                name(b)
            );
            return Err(coded(cx, "ERR_CRYPTO_INCOMPATIBLE_KEY", &text));
        }
    }
    let public = keys::input(cx, data, public_v, Use::ConsumePublic, "options.publicKey")?;
    let private = keys::input(
        cx,
        data,
        private_v,
        Use::ConsumePrivate,
        "options.privateKey",
    )?;
    let public = public.load(cx, false)?;
    let private = private.load(cx, true)?;
    let cost = Cost::short_if(
        private.key_type() != Some(KeyType::Dh) && super::sig::has_fast_curve(&private),
    );
    let work = secret_work(private, public);
    let v = if cx.to_boolean(callback) {
        let name = "DIFFIEHELLMANREQUEST";
        jobs::begin(cx, data, name, cost, work, finish, &[callback])?;
        Local::undefined()
    } else {
        let out = jobs::now(cx, work())?;
        give(cx, data, out)?
    };
    old_kind(cx, nt, v)
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 5] = [
    ("createDiffieHellman", 4, create_dh),
    ("createDiffieHellmanGroup", 1, create_group),
    ("getDiffieHellman", 1, create_group),
    ("createECDH", 1, create_ecdh),
    ("diffieHellman", 2, diffie_hellman),
];
