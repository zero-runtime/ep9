// Ported for ep9 from Node.js lib/internal/crypto/x509.js, lib/internal/tls/common.js and
// src/crypto/{crypto_x509,crypto_pkcs12}.cc (v24.22.1).

//! The class `X509Certificate`, the old object of a certificate (`toLegacyObject`, `tlsSocket.getPeerCertificate`), and
//! `parsePKCS12`.

use std::sync::Arc;

use ep9_crypto::digest::Alg;
use ep9_crypto::key::{KeyData, KeyKind};
use ep9_crypto::pkcs12::{self, Problem};
use ep9_crypto::x509::{Cert, Match, NamePart};
use ep9_vm::{Args, Cx, HostKey, HostTable, IntrinsicId, JsObject, JsResult, JsStr, Local};

use super::args::{Fail, bytes_of, coded, ossl};
use super::calls::{self, read};
use super::checks::{self, old_kind};
use super::data::Data;
use super::native::{self, Class, Native};
use super::{Item, keys, webcrypto};
use crate::keep;
use crate::node::errors;
use crate::node::{buffer, shared};

const FILE: &str = "node:internal/crypto/x509";

/// The getters, in the order of node's class. Each value is made once and kept in the object.
const GETTERS: [&str; 20] = [
    "subject",
    "subjectAltName",
    "issuer",
    "issuerCertificate",
    "infoAccess",
    "validFrom",
    "validTo",
    "validFromDate",
    "validToDate",
    "fingerprint",
    "fingerprint256",
    "fingerprint512",
    "keyUsage",
    "serialNumber",
    "signatureAlgorithm",
    "signatureAlgorithmOid",
    "raw",
    "publicKey",
    "ca",
    "pem",
];

/// What `util.inspect` shows, in this order.
const SHOWN: [&str; 15] = [
    "subject",
    "subjectAltName",
    "issuer",
    "infoAccess",
    "validFrom",
    "validTo",
    "validFromDate",
    "validToDate",
    "fingerprint",
    "fingerprint256",
    "fingerprint512",
    "keyUsage",
    "serialNumber",
    "signatureAlgorithm",
    "signatureAlgorithmOid",
];

pub(super) fn class(t: &mut HostTable) {
    t.file(FILE);
    t.class("X509Certificate", 1, new_certificate);
    t.method(HostKey::For("nodejs.util.inspect.custom"), 2, inspect);
    // (the getter of each place has a function of its own, so that it need not look for its name)
    macro_rules! getters {
        ($($at:literal)*) => { $( t.getter(GETTERS[$at], get_value::<$at>); )* };
    }
    getters!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18);
    t.method("toString", 0, pem);
    t.method("toJSON", 0, pem);
    t.method("checkHost", 2, check::<HOST>);
    t.method("checkEmail", 2, check::<EMAIL>);
    t.method("checkIP", 2, check::<IP>);
    t.method("checkIssued", 1, check_issued);
    t.method("checkPrivateKey", 1, check_private_key);
    t.method("verify", 1, verify);
    t.method("toLegacyObject", 0, to_legacy);
}

/// An X509Certificate.
pub(super) fn object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    nt: Local<'s>,
    cert: Cert,
) -> JsResult<Local<'s, JsObject>> {
    let none = Local::undefined();
    let native = Some(Native::Cert(Arc::new(cert)));
    Class::X509Certificate.object(cx, data, nt, native, &[none, none])
}

/// An X509Certificate whose `issuerCertificate` is `issuer`.
pub(super) fn with_issuer<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    cert: Cert,
    issuer: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let o = object(cx, data, Local::undefined(), cert)?;
    let mut kept = [Local::null(); GETTERS.len()];
    if let Some(place) = GETTERS.iter().position(|name| *name == "issuerCertificate")
        && let Some(place) = kept.get_mut(place)
    {
        *place = issuer;
    }
    let kept = cx.new_record(&kept);
    native::set_first(cx, data, o.into(), kept.into())?;
    Ok(o)
}

fn new_certificate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(webcrypto::no_call(cx, &args));
    }
    let data = Data::of(cx, &args)?;
    let v = args.get(0);
    let bytes = match v.as_string() {
        Some(text) => Some(buffer::utf8_bytes(cx, text)?),
        None if crate::node::process::is_view(cx, v) => bytes_of(cx, v)?,
        None => None,
    };
    let Some(bytes) = bytes else {
        let want = ["string", "Buffer", "TypedArray", "DataView"];
        return Err(checks::invalid_arg_type(cx, "buffer", &want, v));
    };
    let cert = Cert::parse(&bytes).map_err(|e| ossl(cx, &e, "Failed to parse certificate"))?;
    Ok(object(cx, data, nt, cert)?.into())
}

/// The certificate of `v`.
pub(super) fn cert_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Arc<Cert>>> {
    let Some(id) = native::id_of(cx, data, v)? else {
        return Ok(None);
    };
    Ok(match shared(cx)?.crypto.live.borrow_mut().get(id) {
        Some(Native::Cert(cert)) => Some(Arc::clone(cert)),
        _ => None,
    })
}

fn this_cert<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Arc<Cert>)> {
    let data = Data::of(cx, args)?;
    match cert_of(cx, data, this)? {
        Some(cert) => Ok((data, cert)),
        None => Err(errors::invalid_this(cx, "X509Certificate")),
    }
}

// ---- the values -----------------------------------------------------------------------------------

/// A text of a certificate: UTF-8.
fn text<'s>(cx: &mut Cx<'s>, bytes: Option<Vec<u8>>) -> JsResult<Local<'s>> {
    match bytes {
        Some(bytes) => calls::text(cx, &String::from_utf8_lossy(&bytes)),
        None => Ok(Local::undefined()),
    }
}

fn word<'s>(cx: &mut Cx<'s>, text: Option<&str>) -> JsResult<Local<'s>> {
    match text {
        Some(text) => calls::text(cx, text),
        None => Ok(Local::undefined()),
    }
}

/// A Date of this second.
fn date<'s>(cx: &mut Cx<'s>, second: Option<i64>) -> JsResult<Local<'s>> {
    let Some(second) = second else {
        return Ok(Local::undefined());
    };
    let class = cx.intrinsic(IntrinsicId::Date);
    calls::construct(cx, class.into(), &[Local::number(second as f64 * 1000.0)])
}

fn strings<'s>(cx: &mut Cx<'s>, list: Option<Vec<String>>) -> JsResult<Local<'s>> {
    match list {
        Some(list) => Ok(calls::texts(cx, &mut list.iter().map(String::as_str))?.into()),
        None => Ok(Local::undefined()),
    }
}

fn value<'s>(cx: &mut Cx<'s>, data: Data<'s>, cert: &Cert, name: &str) -> JsResult<Local<'s>> {
    match name {
        "subject" => text(cx, cert.name_lines(false)),
        "issuer" => text(cx, cert.name_lines(true)),
        "subjectAltName" => match cert.subject_alt_name() {
            None => Ok(Local::undefined()),
            Some(Some(names)) => text(cx, Some(names)),
            Some(None) => {
                let text = "Failed to format subject alternative name";
                Err(coded(cx, "ERR_CRYPTO_OPERATION_FAILED", text))
            }
        },
        "infoAccess" => text(cx, cert.info_access()),
        "validFrom" => text(cx, cert.valid_text(false)),
        "validTo" => text(cx, cert.valid_text(true)),
        "validFromDate" => date(cx, cert.valid_time(false)),
        "validToDate" => date(cx, cert.valid_time(true)),
        "fingerprint" => calls::text(cx, &cert.fingerprint(Alg::Sha1)),
        "fingerprint256" => calls::text(cx, &cert.fingerprint(Alg::Sha256)),
        "fingerprint512" => calls::text(cx, &cert.fingerprint(Alg::Sha512)),
        "keyUsage" => strings(cx, cert.key_usage()),
        "serialNumber" => word(cx, cert.serial_number().as_deref()),
        "signatureAlgorithm" => word(cx, cert.signature_algorithm()),
        "signatureAlgorithmOid" => word(cx, cert.signature_oid().as_deref()),
        "raw" => {
            let k = data.object(cx, Item::Keep)?;
            buffer::new_buffer(cx, k, cert.der())
        }
        "publicKey" => {
            let key = cert
                .key()
                .map_err(|e| ossl(cx, &e, "Failed to get public key"))?;
            keys::key_object(cx, data, key)
        }
        "ca" => Ok(Local::boolean(cert.is_ca())),
        "pem" => text(cx, cert.pem()),
        _ => Ok(Local::undefined()),
    }
}

/// The value with the place `at` in [`GETTERS`], which the object keeps.
fn kept_value<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
    cert: &Cert,
    at: usize,
) -> JsResult<Local<'s>> {
    let kept = match native::first(cx, data, this)?.as_array() {
        Some(kept) => kept,
        None => {
            // (null: no value so far)
            let kept = cx.new_record(&[Local::null(); GETTERS.len()]);
            native::set_first(cx, data, this, kept.into())?;
            kept
        }
    };
    if let Some(v) = cx.dense_element(kept, at as u64)
        && !v.is_null()
    {
        return Ok(v);
    }
    let v = value(cx, data, cert, GETTERS.get(at).unwrap_or(&""))?;
    Data::from(kept.into()).map_or(Ok(()), |kept| kept.put(cx, at as u64, v))?;
    Ok(v)
}

/// The getter with the place `AT` in [`GETTERS`].
fn get_value<'s, const AT: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    value_at(cx, this, &args, AT)
}

fn value_at<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    at: usize,
) -> JsResult<Local<'s>> {
    let (data, cert) = this_cert(cx, this, args)?;
    kept_value(cx, data, this, &cert, at)
}

fn pem<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    value_at(cx, this, &args, GETTERS.len() - 1)
}

/// `name` and the object `o` as `util.inspect` shows them, for the method `[inspect.custom](depth, options, inspect)`.
pub(super) fn shown<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    name: &str,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    let copy = cx.new_object();
    if let Some(from) = options.as_object() {
        let keys = cx.own_property_keys(from)?;
        let len = read(cx, keys.into(), "length")?.as_number().unwrap_or(0.0);
        for i in 0..len as u64 {
            let key = cx.get_index(keys, i)?;
            let key = cx.to_property_key(key)?;
            if let Some(own) = cx.get_own_property(from, key)?
                && own.enumerable == Some(true)
            {
                let v = cx.get(from, key)?;
                cx.create_data_property_or_throw(copy, key, v)?;
            }
        }
    }
    let depth = match options.is_undefined_or_null() {
        true => Local::null(),
        false => read(cx, options, "depth")?,
    };
    let depth = match depth.as_number() {
        Some(depth) => Local::number(depth - 1.0),
        None => Local::null(),
    };
    calls::add(cx, copy, "depth", depth)?;
    let k = keep::of_global(cx)?;
    let util = crate::node::get(cx, k, "node:util")?;
    let f = read(cx, util, "inspect")?;
    let text = calls::call(cx, f, util, &[o.into(), copy.into()])?;
    let text = cx.to_rust_string(text)?;
    calls::text(cx, &format!("{name} {text}"))
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.get(0).as_number().is_some_and(|depth| depth < 0.0) {
        return Ok(this);
    }
    let (data, cert) = this_cert(cx, this, &args)?;
    let o = cx.new_object();
    for name in SHOWN {
        let at = GETTERS.iter().position(|one| *one == name).unwrap_or(0);
        let v = kept_value(cx, data, this, &cert, at)?;
        calls::add(cx, o, name, v)?;
    }
    shown(cx, &args, "X509Certificate", o)
}

// ---- the checks -----------------------------------------------------------------------------------

/// `getFlags(options)`.
fn flags_of<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<u32> {
    if options.is_undefined() {
        return Ok(0);
    }
    let options = checks::object(cx, options, "options")?.into();
    let subject = read(cx, options, "subject")?;
    let mut flags = 0;
    let mut bits = [(false, false); 4];
    let names = [
        ("wildcards", true),
        ("partialWildcards", true),
        ("multiLabelWildcards", false),
        ("singleLabelSubdomains", false),
    ];
    let subject_text = match subject.is_undefined() {
        true => "default".to_owned(),
        false => {
            let text = checks::string(cx, subject, "options.subject")?;
            cx.to_rust_string(text)?
        }
    };
    for (to, (name, usual)) in bits.iter_mut().zip(names) {
        let v = read(cx, options, name)?;
        let mut is_on = usual;
        if !v.is_undefined() {
            checks::boolean(cx, v, &format!("options.{name}"))?;
            is_on = v.as_bool() == Some(true);
        }
        *to = (is_on, usual);
    }
    match subject_text.as_str() {
        "default" => {}
        "always" => flags |= 0x1,
        "never" => flags |= 0x20,
        _ => {
            return Err(checks::invalid_arg_value(
                cx,
                "options.subject",
                subject,
                None,
            ));
        }
    }
    // (the flags of the library: no wildcards, no partial ones, several labels, one label below a dot)
    for ((is_on, usual), flag) in bits.into_iter().zip([0x2, 0x4, 0x8, 0x10]) {
        if is_on != usual {
            flags |= flag;
        }
    }
    Ok(flags)
}

const HOST: u8 = 0;
const EMAIL: u8 = 1;
const IP: u8 = 2;

fn check<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, cert) = this_cert(cx, this, &args)?;
    let v = args.get(0);
    let name = match WHICH {
        HOST => "name",
        EMAIL => "email",
        _ => "ip",
    };
    let name = checks::string(cx, v, name)?;
    let flags = flags_of(cx, args.get(1))?;
    let name = buffer::utf8_bytes(cx, name)?;
    let found = match WHICH {
        HOST => cert.check_host(&name, flags),
        EMAIL => cert.check_email(&name, flags),
        _ => {
            let ip = String::from_utf8_lossy(&name);
            match ip.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V4(ip)) => cert.check_ip(&ip.octets(), flags),
                Ok(std::net::IpAddr::V6(ip)) => cert.check_ip(&ip.octets(), flags),
                Err(_) => Match::BadName,
            }
        }
    };
    match found {
        Match::No => Ok(Local::undefined()),
        Match::Yes(Some(name)) => text(cx, Some(name)),
        Match::Yes(None) => Ok(v),
        Match::BadName => Err(coded(cx, "ERR_INVALID_ARG_VALUE", "Invalid name")),
        Match::Failed => Err(coded(cx, "ERR_CRYPTO_OPERATION_FAILED", "Operation failed")),
    }
}

fn check_issued<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, cert) = this_cert(cx, this, &args)?;
    let v = args.get(0);
    match cert_of(cx, data, v)? {
        Some(issuer) => Ok(Local::boolean(cert.is_issued_by(&issuer))),
        None => Err(checks::invalid_arg_type(
            cx,
            "otherCert",
            &["X509Certificate"],
            v,
        )),
    }
}

/// The key of the argument `pkey`, which must be of the kind `kind`.
fn key_arg<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
    kind: KeyKind,
) -> JsResult<Arc<KeyData>> {
    let Some(key) = keys::of_key_object(cx, data, v)? else {
        return Err(checks::invalid_arg_type(cx, "pkey", &["KeyObject"], v));
    };
    match key.kind() == kind {
        true => Ok(key),
        false => Err(checks::invalid_arg_value(cx, "pkey", v, None)),
    }
}

fn check_private_key<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, cert) = this_cert(cx, this, &args)?;
    let key = key_arg(cx, data, args.get(0), KeyKind::Private)?;
    Ok(Local::boolean(cert.check_private_key(&key)))
}

fn verify<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, cert) = this_cert(cx, this, &args)?;
    let key = key_arg(cx, data, args.get(0), KeyKind::Public)?;
    Ok(Local::boolean(cert.verify_with(&key)))
}

// ---- the old object -------------------------------------------------------------------------------

fn to_legacy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, cert) = this_cert(cx, this, &args)?;
    Ok(legacy(cx, data, &cert)?.into())
}

/// The parts of a name: an object with no prototype. A key that comes again has an Array.
fn name_object<'s>(cx: &mut Cx<'s>, parts: Option<Vec<NamePart>>) -> JsResult<Local<'s>> {
    let Some(parts) = parts else {
        return Ok(Local::undefined());
    };
    let o = cx.new_object_with_proto(Local::null());
    for (name, v) in parts {
        let v = text(cx, Some(v))?;
        let key = cx.key(&name);
        let there = cx.get(o, key)?;
        if there.is_undefined() {
            cx.create_data_property_or_throw(o, key, v)?;
            continue;
        }
        let list = match there.as_array() {
            Some(list) => list,
            None => {
                let list = cx.new_array();
                cx.create_data_property_index_or_throw(list, 0, there)?;
                cx.create_data_property_or_throw(o, key, list)?;
                list
            }
        };
        let len = read(cx, list.into(), "length")?.as_number().unwrap_or(0.0);
        cx.create_data_property_index_or_throw(list, len as u64, v)?;
    }
    Ok(o.into())
}

/// `infoAccess` of an old object, as `translatePeerCertificate` makes it: the lines `key:value` as lists by their keys.
pub(in crate::node) fn info_object<'s>(cx: &mut Cx<'s>, lines: &[u8]) -> JsResult<Local<'s>> {
    let o = cx.new_object_with_proto(Local::null());
    let lines = String::from_utf8_lossy(lines);
    for line in lines.split('\n') {
        let Some((name, v)) = line.split_once(':') else {
            continue;
        };
        let mut v = calls::text(cx, v)?;
        if let Some(text) = v.as_string()
            && is_quoted(cx, text)?
        {
            let k = keep::of_global(cx)?;
            let parse = keep::json_parse(cx, k)?;
            v = calls::call(cx, parse, Local::undefined(), &[v])?;
        }
        let key = cx.key(name);
        let list = match cx.get(o, key)?.as_array() {
            Some(list) => list,
            None => {
                let list = cx.new_array();
                cx.create_data_property_or_throw(o, key, list)?;
                list
            }
        };
        let len = read(cx, list.into(), "length")?.as_number().unwrap_or(0.0);
        cx.create_data_property_index_or_throw(list, len as u64, v)?;
    }
    Ok(o.into())
}

fn is_quoted<'s>(cx: &mut Cx<'s>, text: Local<'s, ep9_vm::JsString>) -> JsResult<bool> {
    let flat = cx.flatten(text)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(units) => units.first() == Some(&b'"'),
        JsStr::Utf16(units) => units.first() == Some(&u16::from(b'"')),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<String>()
}

/// `X509ToObject`.
pub(super) fn legacy<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    cert: &Cert,
) -> JsResult<Local<'s, JsObject>> {
    let none = Local::undefined();
    let k = data.object(cx, Item::Keep)?;
    let (mut modulus, mut exponent, mut pubkey) = (none, none, none);
    let (mut bits, mut asn1, mut nist) = (none, none, none);
    if let Ok(key) = cert.key() {
        let details = key.details();
        if let Some(parts) = key.rsa_parts() {
            for (name, bytes) in &parts {
                let digits = hex(bytes);
                let digits = digits.trim_start_matches('0');
                match *name {
                    "n" => modulus = calls::text(cx, digits)?,
                    "e" => {
                        let text = format!("0x{}", digits.to_ascii_lowercase());
                        exponent = calls::text(cx, &text)?;
                    }
                    _ => {}
                }
            }
            bits = Local::number(key.bits() as f64);
            if let Ok(der) = key.write_public(ep9_crypto::key::Encoding::Spki, false) {
                pubkey = buffer::new_buffer(cx, k, &der)?;
            }
        } else if let Some(curve) = details.curve {
            bits = Local::number(curve.bits() as f64);
            if let Some(point) = key.raw_public(false) {
                pubkey = buffer::new_buffer(cx, k, &point)?;
            }
            asn1 = calls::text(cx, curve.name())?;
            nist = word(cx, curve.nist_name())?;
        }
    }
    let alt = match cert.subject_alt_name() {
        Some(Some(names)) => text(cx, Some(names))?,
        Some(None) => calls::text(cx, "DNS:")?,
        None => none,
    };
    let info = match cert.info_access() {
        Some(lines) => info_object(cx, &lines)?,
        None => none,
    };
    let subject = name_object(cx, cert.name_parts(false))?;
    let issuer = name_object(cx, cert.name_parts(true))?;
    let o = cx.new_object();
    for (name, v) in [
        ("subject", subject),
        ("issuer", issuer),
        ("subjectaltname", alt),
        ("infoAccess", info),
        ("ca", Local::boolean(cert.is_ca())),
        ("modulus", modulus),
        ("exponent", exponent),
        ("pubkey", pubkey),
        ("bits", bits),
        ("valid_from", value(cx, data, cert, "validFrom")?),
        ("valid_to", value(cx, data, cert, "validTo")?),
        ("fingerprint", value(cx, data, cert, "fingerprint")?),
        ("fingerprint256", value(cx, data, cert, "fingerprint256")?),
        ("fingerprint512", value(cx, data, cert, "fingerprint512")?),
        ("ext_key_usage", value(cx, data, cert, "keyUsage")?),
        ("serialNumber", value(cx, data, cert, "serialNumber")?),
        ("raw", value(cx, data, cert, "raw")?),
        ("asn1Curve", asn1),
        ("nistCurve", nist),
    ] {
        calls::add(cx, o, name, v)?;
    }
    Ok(o)
}

// ---- parsePKCS12 ----------------------------------------------------------------------------------

/// `parsePKCS12(bundle, options)`.
fn parse_pkcs12<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let none = Local::undefined();
    let Some(bytes) = bytes_of(cx, args.get(0))? else {
        let want = ["ArrayBuffer", "TypedArray", "DataView", "Buffer"];
        return Err(checks::invalid_arg_type(cx, "bundle", &want, args.get(0)));
    };
    let mut pass = None;
    if !args.get(1).is_undefined() {
        let options = checks::object(cx, args.get(1), "options")?;
        let v = read(cx, options.into(), "passphrase")?;
        if !v.is_undefined() {
            let name = "options.passphrase";
            let bytes = ep9_crypto::wiped::Wiped::from(super::args::bytes(cx, v, name, none)?);
            if bytes.contains(&0) {
                let reason = Some("must not contain null bytes");
                return Err(checks::invalid_arg_value(cx, name, v, reason));
            }
            pass = Some(bytes);
        }
    }
    let bundle = pkcs12::read(&bytes, pass.as_deref()).map_err(|e| match e {
        Problem::NotRecognized(_) => {
            Fail::failed("Input is not a valid PKCS#12 structure").throw(cx)
        }
        Problem::Failed(e) => ossl(cx, &e, "Unable to parse PKCS#12 data"),
    })?;
    let key = match bundle.key {
        Some(key) => keys::key_object(cx, data, key)?,
        None => Local::null(),
    };
    let cert = match bundle.cert {
        Some(cert) => object(cx, data, none, cert)?.into(),
        None => Local::null(),
    };
    let more = cx.new_array();
    for (i, cert) in (0..).zip(bundle.chain) {
        let cert = object(cx, data, none, cert)?;
        cx.create_data_property_index_or_throw(more, i, cert)?;
    }
    let o = cx.new_object();
    calls::add(cx, o, "privateKey", key)?;
    calls::add(cx, o, "certificate", cert)?;
    calls::add(cx, o, "additionalCertificates", more.into())?;
    old_kind(cx, nt, o.into())
}

pub(super) const FUNCTIONS: [(&str, u32, ep9_vm::HostFn); 1] = [("parsePKCS12", 1, parse_pkcs12)];
