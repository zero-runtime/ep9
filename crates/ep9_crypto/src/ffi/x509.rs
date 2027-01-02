// Ported for ep9 from Node.js src/crypto/crypto_x509.cc, crypto_spkac.cc and deps/ncrypto/ncrypto.cc (v24.22.1).

//! Certificates: a port of `X509View` and of the printers of node's ncrypto, which escape the names themselves.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{Arc, OnceLock};

use ep9_platform::simd_codec::base64_decode_forgiving_vec;

use super::bn::Bn;
use super::err::OsslError;
use super::pkey::{Evp, Pkey};
use super::{Bio, Passphrase, c, der, err, fixed_text, give_passphrase, long, slice};
use crate::digest::{Alg, Sum};
use crate::key::KeyData;
use crate::wiped::Wiped;

owned!(X509(c::X509), c::X509_free);
owned!(X509Crl(c::X509_CRL), c::X509_CRL_free);

struct Inner {
    x: X509,
    der: OnceLock<Box<[u8]>>,
}

// SAFETY: aws-lc counts the references of a certificate with atomics and locks the parts that it makes later
// (`X509.lock`); nothing changes the certificate after it was read.
unsafe impl Send for Inner {}
// SAFETY: as above.
unsafe impl Sync for Inner {}

/// A certificate. It never changes.
#[derive(Clone)]
pub struct Cert(Arc<Inner>);

impl PartialEq for Cert {
    fn eq(&self, other: &Cert) -> bool {
        self.same(other)
    }
}

impl Eq for Cert {}

impl std::fmt::Debug for Cert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cert({} bytes)", self.der().len())
    }
}

/// A list of certificates that are no longer valid.
pub struct Crl(pub(super) X509Crl);

// SAFETY: as for a certificate.
unsafe impl Send for Crl {}
// SAFETY: as above.
unsafe impl Sync for Crl {}

/// The result of a question like "is this certificate for that host".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
    No,
    /// With the name in the certificate that matched, when the library says it.
    Yes(Option<Vec<u8>>),
    /// The question has a name that is none.
    BadName,
    Failed,
}

/// A part of a name: its key, and its text as UTF-8.
pub type NamePart = (String, Vec<u8>);

type Gen = c::GENERAL_NAME_st;

/// The bytes of an ASN.1 text.
///
/// # Safety
/// `s` is null or a live object that lives as long as the result is used.
unsafe fn asn1_bytes<'a>(s: *const c::ASN1_STRING) -> Option<&'a [u8]> {
    if s.is_null() {
        return None;
    }
    // SAFETY: the rule of this function.
    unsafe {
        let len = usize::try_from(c::ASN1_STRING_length(s)).ok()?;
        Some(slice(c::ASN1_STRING_get0_data(s), len))
    }
}

/// The name of an object, or with `as_oid` its numbers.
///
/// # Safety
/// `object` is null or live.
unsafe fn object_text(object: *const c::ASN1_OBJECT, as_oid: bool) -> Option<String> {
    if object.is_null() {
        return None;
    }
    let flag = c_int::from(as_oid);
    // SAFETY: the rule of this function; with no buffer the function gives the length.
    unsafe {
        let len = c::OBJ_obj2txt(std::ptr::null_mut(), 0, object, flag);
        let size = usize::try_from(len).ok().filter(|n| *n > 0)?;
        let mut out = vec![0u8; size + 1];
        c::OBJ_obj2txt(out.as_mut_ptr().cast::<c_char>(), len + 1, object, flag);
        out.truncate(size);
        String::from_utf8(out).ok()
    }
}

/// node: `PrintAltName`. A name that could be read as something else is written as a JSON text.
fn add_alt_name(out: &mut Vec<u8>, name: &[u8], is_utf8: bool) {
    let is_plain = |b: u8| match b {
        b'"' | b'\\' | b',' | b'\'' => false,
        b' '..=b'~' => true,
        0x80.. => is_utf8,
        _ => false,
    };
    if name.iter().all(|b| is_plain(*b)) {
        return out.extend_from_slice(name);
    }
    out.push(b'"');
    for &b in name {
        match b {
            b'\\' => out.extend(b"\\\\"),
            b'"' => out.extend(b"\\\""),
            b'\'' => out.push(b),
            _ if is_plain(b) => out.push(b),
            _ => out.extend(format!("\\u00{b:02x}").bytes()),
        }
    }
    out.push(b'"');
}

/// node: `PrintGeneralName`. False: the value is broken.
///
/// # Safety
/// `name` is null or live.
unsafe fn add_general_name(out: &mut Vec<u8>, name: *const Gen) -> bool {
    // SAFETY: the rule of this function; the field of the union is the one that the type says.
    unsafe {
        let Some(name) = name.as_ref() else {
            return false;
        };
        let text = match name.type_ {
            c::GEN_DNS => Some((&b"DNS:"[..], name.d.dNSName)),
            c::GEN_EMAIL => Some((&b"email:"[..], name.d.rfc822Name)),
            c::GEN_URI => Some((&b"URI:"[..], name.d.uniformResourceIdentifier)),
            _ => None,
        };
        if let Some((kind, text)) = text {
            let Some(text) = asn1_bytes(text.cast()) else {
                return false;
            };
            out.extend_from_slice(kind);
            add_alt_name(out, text, false);
            return true;
        }
        match name.type_ {
            c::GEN_DIRNAME => {
                let flags = c::XN_FLAG_RFC2253 as u64
                    & !(c::ASN1_STRFLGS_ESC_MSB as u64)
                    & !(c::ASN1_STRFLGS_ESC_CTRL as u64);
                let Some(text) = name_text(name.d.directoryName, flags) else {
                    return false;
                };
                out.extend(b"DirName:");
                add_alt_name(out, &text, true);
            }
            c::GEN_IPADD => {
                let Some(ip) = asn1_bytes(name.d.iPAddress.cast()) else {
                    return false;
                };
                out.extend(b"IP Address:");
                out.extend(match ip {
                    [a, b, c, d] => format!("{a}.{b}.{c}.{d}").into_bytes(),
                    _ if ip.len() == 16 => {
                        let parts = ip.as_chunks::<2>().0.iter();
                        let parts: Vec<String> = parts
                            .map(|p| format!("{:X}", u16::from_be_bytes(*p)))
                            .collect();
                        parts.join(":").into_bytes()
                    }
                    _ => b"<invalid>".to_vec(),
                });
            }
            c::GEN_RID => {
                let Some(oid) = object_text(name.d.registeredID, true) else {
                    return false;
                };
                out.extend(b"Registered ID:");
                out.extend(oid.bytes());
            }
            c::GEN_OTHERNAME => out.extend(b"othername:<unsupported>"),
            c::GEN_X400 => out.extend(b"X400Name:<unsupported>"),
            c::GEN_EDIPARTY => out.extend(b"EdiPartyName:<unsupported>"),
            _ => return false,
        }
        true
    }
}

/// A name as text (`X509_NAME_print_ex`).
///
/// # Safety
/// `name` is null or live.
unsafe fn name_text(name: *const c::X509_NAME, flags: u64) -> Option<Vec<u8>> {
    if name.is_null() {
        return None;
    }
    let bio = Bio::empty()?;
    // SAFETY: the rule of this function.
    let done = unsafe { c::X509_NAME_print_ex(bio.ptr(), name, 0, flags as _) };
    (done >= 0).then(|| bio.bytes())
}

/// The objects of a stack.
///
/// # Safety
/// `stack` is null or a live stack of `T`.
unsafe fn items<T>(stack: *const c_void) -> Vec<*mut T> {
    if stack.is_null() {
        return Vec::new();
    }
    let stack = stack.cast::<c::OPENSSL_STACK>();
    // SAFETY: the rule of this function.
    unsafe {
        let len = c::OPENSSL_sk_num(stack);
        (0..len)
            .map(|i| c::OPENSSL_sk_value(stack, i).cast::<T>())
            .collect()
    }
}

impl Cert {
    pub(super) fn of(x: X509) -> Cert {
        Cert(Arc::new(Inner {
            x,
            der: OnceLock::new(),
        }))
    }

    /// One more reference to a certificate of the library.
    ///
    /// # Safety
    /// `x` is live.
    pub(super) unsafe fn share(x: *mut c::X509) -> Option<Cert> {
        // SAFETY: the rule of this function.
        unsafe {
            c::X509_up_ref(x);
            X509::of(x).map(Cert::of)
        }
    }

    pub(super) fn ptr(&self) -> *mut c::X509 {
        self.0.x.ptr()
    }

    pub fn from_der(bytes: &[u8]) -> Result<Cert, OsslError> {
        err::clear();
        let fail = || OsslError::first("Failed to read certificate");
        let mut at = bytes.as_ptr();
        let len = long(bytes.len()).ok_or_else(fail)?;
        // SAFETY: `at` points to `len` bytes; the result is ours.
        let x = unsafe { X509::of(c::d2i_X509(std::ptr::null_mut(), &raw mut at, len)) };
        x.map(Cert::of).ok_or_else(fail)
    }

    /// A certificate in a plain PEM block at the start of `text`, with nothing behind it in the block. `None`: the
    /// reader of the library has to look. (Its base64 takes the same time for each byte, which a key needs; for a
    /// certificate that is a fifth of the time of the constructor.)
    fn of_plain_pem(text: &[u8]) -> Option<Cert> {
        let text = text.strip_prefix(b"-----BEGIN CERTIFICATE-----")?;
        let (body, end) = text.split_at_checked(text.iter().position(|b| *b == b'-')?)?;
        let is_line =
            (body.starts_with(b"\n") || body.starts_with(b"\r\n")) && body.ends_with(b"\n");
        let after = end.strip_prefix(b"-----END CERTIFICATE-----")?;
        let is_end = after.is_empty() || matches!(after.first(), Some(b'\n' | b'\r'));
        if !is_line || !is_end {
            return None;
        }
        // Only handle canonical PEM bodies containing base64 bytes and CR/LF here;
        // fall back to `PEM_read_bio_X509_AUX` for spaces, tabs, formfeeds, or other bytes.
        if body
            .iter()
            .any(|b| matches!(b, b'\x0c' | b'\x0b' | b' ' | b'\t'))
        {
            return None;
        }
        let is_space = |b: &&u8| matches!(**b, b'\n' | b'\r');
        let letters = body.len() - body.iter().filter(is_space).count();
        let mut der: Vec<u8> = Vec::new();
        base64_decode_forgiving_vec(body, &mut der)
            .ok()
            .filter(|()| letters % 4 == 0)?;
        let mut at = der.as_ptr();
        let len = long(der.len())?;
        // SAFETY: `at` points to `len` bytes, and the function moves it to the end of what it read; the result is ours.
        let x = unsafe { X509::of(c::d2i_X509(std::ptr::null_mut(), &raw mut at, len)) };
        let cert = x.filter(|_| at == der.as_ptr_range().end).map(Cert::of);
        err::clear();
        cert
    }

    /// node: `X509Pointer::Parse`: the first PEM block, or DER.
    pub fn parse(bytes: &[u8]) -> Result<Cert, OsslError> {
        if let Some(cert) = Cert::of_plain_pem(bytes) {
            return Ok(cert);
        }
        err::clear();
        let pass = Passphrase(None);
        let none = std::ptr::null_mut();
        // SAFETY: live objects; the result is ours.
        let x = Bio::of_bytes(bytes).and_then(|bio| unsafe {
            X509::of(c::PEM_read_bio_X509_AUX(
                bio.ptr(),
                none,
                Some(give_passphrase),
                pass.ptr(),
            ))
        });
        if let Some(x) = x {
            err::clear();
            return Ok(Cert::of(x));
        }
        // (the errors of the PEM reader stay in front, as in node)
        let mut at = bytes.as_ptr();
        // SAFETY: `at` points to the bytes; the result is ours.
        let x = long(bytes.len()).and_then(|len| unsafe {
            X509::of(c::d2i_X509(std::ptr::null_mut(), &raw mut at, len))
        });
        match x {
            Some(x) => {
                err::clear();
                Ok(Cert::of(x))
            }
            None => Err(OsslError::first("")),
        }
    }

    /// The DER bytes.
    pub fn der(&self) -> &[u8] {
        self.0.der.get_or_init(|| {
            // SAFETY: a live certificate.
            let bytes = unsafe { der(|out| c::i2d_X509(self.ptr(), out)) };
            bytes.unwrap_or_default().into_boxed_slice()
        })
    }

    pub fn pem(&self) -> Option<Vec<u8>> {
        super::pkey::pem(c"CERTIFICATE", self.der())
    }

    /// The same bytes.
    pub fn same(&self, other: &Cert) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.der() == other.der()
    }

    pub fn is_self_signed(&self) -> bool {
        self.is_issued_by(self)
    }

    /// The subject and the issuer have one name.
    pub(super) fn names_itself(&self) -> bool {
        // SAFETY: two names of a live certificate.
        unsafe { c::X509_NAME_cmp(self.name(false), self.name(true)) == 0 }
    }

    fn name(&self, is_issuer: bool) -> *const c::X509_NAME {
        // SAFETY: a live certificate; the name lives as long as it.
        unsafe {
            match is_issuer {
                true => c::X509_get_issuer_name(self.ptr()),
                false => c::X509_get_subject_name(self.ptr()),
            }
        }
    }

    /// The name of the subject or the issuer, one part in each line.
    pub fn name_lines(&self, is_issuer: bool) -> Option<Vec<u8>> {
        let flags = c::ASN1_STRFLGS_ESC_2253
            | c::ASN1_STRFLGS_ESC_CTRL
            | c::ASN1_STRFLGS_UTF8_CONVERT
            | c::XN_FLAG_SEP_MULTILINE
            | c::XN_FLAG_FN_SN;
        // SAFETY: a name of a live certificate.
        let text = unsafe { name_text(self.name(is_issuer), flags as u64) };
        err::clear();
        text
    }

    /// The parts of the name that are texts. `None`: one of them cannot be read.
    pub fn name_parts(&self, is_issuer: bool) -> Option<Vec<NamePart>> {
        let name = self.name(is_issuer);
        // SAFETY: a name of a live certificate and its parts; the text of `to_UTF8` is ours to free.
        let parts = unsafe {
            (0..c::X509_NAME_entry_count(name))
                .map(|i| {
                    let entry = c::X509_NAME_get_entry(name, i);
                    let object = c::X509_NAME_ENTRY_get_object(entry);
                    let value = c::X509_NAME_ENTRY_get_data(entry);
                    let key = match c::OBJ_obj2nid(object) {
                        0 => object_text(object, false)?,
                        nid => fixed_text(c::OBJ_nid2sn(nid))?.to_owned(),
                    };
                    let is_text = matches!(
                        c::ASN1_STRING_type(value),
                        c::V_ASN1_UTF8STRING
                            | c::V_ASN1_NUMERICSTRING
                            | c::V_ASN1_PRINTABLESTRING
                            | c::V_ASN1_T61STRING
                            | c::V_ASN1_IA5STRING
                            | c::V_ASN1_UTCTIME
                            | c::V_ASN1_GENERALIZEDTIME
                            | c::V_ASN1_ISO64STRING
                            | c::V_ASN1_UNIVERSALSTRING
                            | c::V_ASN1_BMPSTRING
                    );
                    if !is_text {
                        return Some(None);
                    }
                    let mut text: *mut u8 = std::ptr::null_mut();
                    let len = c::ASN1_STRING_to_UTF8(&raw mut text, value);
                    let Ok(len) = usize::try_from(len) else {
                        return Some(None);
                    };
                    let bytes = slice(text, len).to_vec();
                    c::OPENSSL_free(text.cast());
                    Some(Some((key, bytes)))
                })
                .collect::<Option<Vec<_>>>()
                .map(|parts| parts.into_iter().flatten().collect())
        };
        err::clear();
        parts
    }

    /// The value of the first extension with the number `nid`.
    fn extension(&self, nid: c_int) -> Option<*const c::X509_EXTENSION> {
        // SAFETY: a live certificate; the extension lives as long as it.
        unsafe {
            let at = c::X509_get_ext_by_NID(self.ptr(), nid, -1);
            (at >= 0).then(|| c::X509_get_ext(self.ptr(), at).cast_const())
        }
    }

    /// The names of `subjectAltName`. `None`: there is no such extension. `Some(None)`: its value is broken.
    pub fn subject_alt_name(&self) -> Option<Option<Vec<u8>>> {
        let ext = self.extension(c::NID_subject_alt_name)?;
        // SAFETY: a live extension; the value is ours to free.
        let text = unsafe {
            let names = c::X509V3_EXT_d2i(ext);
            let list = items::<Gen>(names);
            let mut out = Vec::new();
            let is_right = !list.is_empty()
                && list.iter().enumerate().all(|(i, name)| {
                    if i != 0 {
                        out.extend(b", ");
                    }
                    add_general_name(&mut out, *name)
                });
            if !names.is_null() {
                c::GENERAL_NAMES_free(names.cast());
            }
            is_right.then_some(out)
        };
        err::clear();
        Some(text)
    }

    /// The lines of the extension `authorityInfoAccess`.
    pub fn info_access(&self) -> Option<Vec<u8>> {
        let ext = self.extension(c::NID_info_access)?;
        // SAFETY: a live extension; the value is ours to free.
        let text = unsafe {
            let all = c::X509V3_EXT_d2i(ext);
            let list = items::<c::ACCESS_DESCRIPTION_st>(all);
            let mut out = Vec::new();
            let is_right = !list.is_empty()
                && list.iter().all(|item| {
                    let Some(item) = item.as_ref() else {
                        return false;
                    };
                    let Some(method) = object_text(item.method, false) else {
                        return false;
                    };
                    if !out.is_empty() {
                        out.push(b'\n');
                    }
                    out.extend(method.bytes());
                    out.extend(b" - ");
                    add_general_name(&mut out, item.location)
                });
            if !all.is_null() {
                c::AUTHORITY_INFO_ACCESS_free(all.cast());
            }
            is_right.then_some(out)
        };
        err::clear();
        text
    }

    /// The object identifiers of the extension `extKeyUsage`.
    pub fn key_usage(&self) -> Option<Vec<String>> {
        let ext = self.extension(c::NID_ext_key_usage)?;
        // SAFETY: a live extension; the value is ours to free.
        let out = unsafe {
            let all = c::X509V3_EXT_d2i(ext);
            let list = items::<c::ASN1_OBJECT>(all);
            let out = list.iter().map(|o| object_text(*o, true)).collect();
            if !all.is_null() {
                c::EXTENDED_KEY_USAGE_free(all.cast());
            }
            match all.is_null() {
                true => None,
                false => out,
            }
        };
        err::clear();
        out
    }

    fn time(&self, is_end: bool) -> *const c::ASN1_TIME {
        // SAFETY: a live certificate; the time lives as long as it.
        unsafe {
            match is_end {
                true => c::X509_get0_notAfter(self.ptr()),
                false => c::X509_get0_notBefore(self.ptr()),
            }
        }
    }

    /// The start or the end of the time in which the certificate is valid, in seconds from 1970.
    pub fn valid_time(&self, is_end: bool) -> Option<i64> {
        let mut out = 0i64;
        // SAFETY: a time of a live certificate.
        let done = unsafe { c::ASN1_TIME_to_posix(self.time(is_end), &raw mut out) };
        err::clear();
        (done == 1).then_some(out)
    }

    /// The same as text.
    pub fn valid_text(&self, is_end: bool) -> Option<Vec<u8>> {
        if self.valid_time(is_end).is_none() {
            return Some(b"Bad time value".to_vec());
        }
        let bio = Bio::empty()?;
        // SAFETY: live objects.
        let done = unsafe { c::ASN1_TIME_print(bio.ptr(), self.time(is_end)) };
        err::clear();
        (done == 1).then(|| bio.bytes())
    }

    /// The long name of the algorithm of the signature.
    pub fn signature_algorithm(&self) -> Option<&'static str> {
        // SAFETY: a live certificate, and a name in a table of the library.
        unsafe {
            match c::X509_get_signature_nid(self.ptr()) {
                0 => None,
                nid => fixed_text(c::OBJ_nid2ln(nid)),
            }
        }
    }

    pub fn signature_oid(&self) -> Option<String> {
        // SAFETY: a live certificate; the algorithm and its object live as long as it.
        unsafe {
            let mut alg = std::ptr::null();
            c::X509_get0_signature(std::ptr::null_mut(), &raw mut alg, self.ptr());
            let mut object = std::ptr::null();
            let none: *mut c_void = std::ptr::null_mut();
            c::X509_ALGOR_get0(&raw mut object, none.cast(), none.cast(), alg);
            object_text(object, true)
        }
    }

    /// The number of the certificate in hex digits, in capital letters.
    pub fn serial_number(&self) -> Option<String> {
        // SAFETY: a live certificate; the number and its text are ours to free.
        let text = unsafe {
            let n =
                c::ASN1_INTEGER_to_BN(c::X509_get_serialNumber(self.ptr()), std::ptr::null_mut());
            let text = c::BN_bn2hex(Bn::of(n)?.ptr());
            let out = (!text.is_null())
                .then(|| CStr::from_ptr(text).to_string_lossy().to_ascii_uppercase());
            c::OPENSSL_free(text.cast());
            out
        };
        err::clear();
        text
    }

    pub(crate) fn public_key(&self) -> Option<Pkey> {
        // SAFETY: a live certificate; the key is ours.
        Pkey::of_evp(unsafe { Evp::of(c::X509_get_pubkey(self.ptr())) }?)
    }

    /// The bytes of the public key in the certificate.
    pub fn spki(&self) -> Option<Vec<u8>> {
        // SAFETY: a live certificate; the key lives as long as it.
        unsafe { der(|out| c::i2d_X509_PUBKEY(c::X509_get_X509_PUBKEY(self.ptr()), out)) }
    }

    /// The public key.
    pub fn key(&self) -> Result<Arc<KeyData>, OsslError> {
        err::clear();
        match self.public_key() {
            Some(key) => Ok(KeyData::of(key, false)),
            None => Err(OsslError::first("")),
        }
    }

    pub fn is_ca(&self) -> bool {
        // (as OpenSSL: a certificate with no such extension is none, also an old one that signed itself)
        // SAFETY: a live certificate.
        let is_ca = unsafe { c::X509_check_ca(self.ptr()) } == 1;
        err::clear();
        is_ca && self.extension(c::NID_basic_constraints).is_some()
    }

    /// The names and the key numbers fit. (The signature is not looked at: node does not either.)
    pub fn is_issued_by(&self, issuer: &Cert) -> bool {
        // SAFETY: live certificates.
        let is_issued = unsafe { c::X509_check_issued(issuer.ptr(), self.ptr()) } == 0;
        err::clear();
        is_issued
    }

    /// The private key belongs to the certificate.
    pub fn check_private_key(&self, key: &KeyData) -> bool {
        let is_right = match (key.pkey(), self.public_key()) {
            (Some(key), Some(own)) => key.same_public(&own),
            _ => false,
        };
        err::clear();
        is_right
    }

    /// The signature of the certificate is from this key.
    pub fn verify_with(&self, key: &KeyData) -> bool {
        // SAFETY: live objects.
        let is_right = key
            .pkey()
            .is_some_and(|key| unsafe { c::X509_verify(self.ptr(), key.ptr()) == 1 });
        err::clear();
        is_right
    }

    /// `checkHost`, with the flags of OpenSSL.
    pub fn check_host(&self, name: &[u8], flags: u32) -> Match {
        if name.is_empty() {
            // (the library would look for the end of the text by itself, at a place that is none)
            return Match::No;
        }
        let mut found: *mut c_char = std::ptr::null_mut();
        // SAFETY: a live certificate; the slice goes with its length; the text is ours to free.
        unsafe {
            let (at, len) = (name.as_ptr().cast(), name.len());
            let done = c::X509_check_host(self.ptr(), at, len, flags, &raw mut found);
            let peer = (!found.is_null()).then(|| CStr::from_ptr(found).to_bytes().to_vec());
            c::OPENSSL_free(found.cast());
            Match::of(done, peer)
        }
    }

    pub fn check_email(&self, name: &[u8], flags: u32) -> Match {
        if name.is_empty() {
            return Match::No;
        }
        let (at, len) = (name.as_ptr().cast(), name.len());
        // SAFETY: a live certificate; the slice goes with its length.
        Match::of(
            unsafe { c::X509_check_email(self.ptr(), at, len, flags) },
            None,
        )
    }

    /// `ip`: 4 or 16 bytes.
    pub fn check_ip(&self, ip: &[u8], flags: u32) -> Match {
        // SAFETY: a live certificate; the slice goes with its length.
        Match::of(
            unsafe { c::X509_check_ip(self.ptr(), ip.as_ptr(), ip.len(), flags) },
            None,
        )
    }

    /// The digest of the DER bytes, as `AB:CD:..`.
    pub fn fingerprint(&self, alg: Alg) -> String {
        let mut sum = Sum::new(alg);
        sum.update(self.der());
        let (bytes, size) = sum.finish();
        let parts = bytes.iter().take(size).map(|b| format!("{b:02X}"));
        parts.collect::<Vec<_>>().join(":")
    }
}

impl Match {
    fn of(done: c_int, peer: Option<Vec<u8>>) -> Match {
        err::clear();
        match done {
            0 => Match::No,
            1 => Match::Yes(peer),
            -2 => Match::BadName,
            _ => Match::Failed,
        }
    }
}

/// The blocks of `text` with one of the names of a certificate, up to its end or to one that cannot be read. The errors
/// of that place wait in the queue.
fn cert_blocks(text: &[u8]) -> Vec<Cert> {
    read_all(text, |bio| {
        let none = std::ptr::null_mut();
        let pass = Passphrase(None);
        // SAFETY: live objects; the result is ours.
        unsafe {
            X509::of(c::PEM_read_bio_X509_AUX(
                bio.ptr(),
                none,
                Some(give_passphrase),
                pass.ptr(),
            ))
        }
        .map(Cert::of)
    })
}

/// Whether the text ended, and no block was broken.
fn is_end() -> bool {
    err::parts(err::peek_last()) == (c::ERR_LIB_PEM, c::PEM_R_NO_START_LINE)
}

/// All certificates of a PEM text. None is an error. A broken block ends the list, as with `ca` of node.
pub fn certs_from_pem(text: &[u8]) -> Result<Vec<Cert>, OsslError> {
    let all = cert_blocks(text);
    let e = OsslError::first("PEM_read_bio_X509");
    match all.is_empty() {
        true => Err(e),
        false => Ok(all),
    }
}

/// A certificate and those that came with it. A broken block is an error, as with `cert` of node: a server would send a
/// part of its chain.
pub fn chain_from_pem(text: &[u8]) -> Result<Vec<Cert>, OsslError> {
    let all = cert_blocks(text);
    let is_whole = is_end() && !all.is_empty();
    let e = OsslError::first("PEM_read_bio_X509");
    match is_whole {
        true => Ok(all),
        false => Err(e),
    }
}

/// The certificates of a file of authorities: those in front of a broken block, and the error of that block. No block at
/// all is no error, as with `NODE_EXTRA_CA_CERTS` of node. (Node takes the newest error of the queue here, and no stack.)
pub fn roots_from_pem(text: &[u8]) -> (Vec<Cert>, Option<OsslError>) {
    let all = cert_blocks(text);
    if is_end() {
        err::clear();
        return (all, None);
    }
    (all, Some(OsslError::newest("PEM_read_bio_X509")))
}

/// All `X509 CRL` blocks of a PEM text, up to a broken one. None is an error.
pub fn crls_from_pem(text: &[u8]) -> Result<Vec<Crl>, OsslError> {
    let all = read_all(text, |bio| {
        let none = std::ptr::null_mut();
        let pass = Passphrase(None);
        // SAFETY: live objects; the result is ours.
        unsafe {
            X509Crl::of(c::PEM_read_bio_X509_CRL(
                bio.ptr(),
                none,
                Some(give_passphrase),
                pass.ptr(),
            ))
        }
        .map(Crl)
    });
    let e = OsslError::first("Failed to parse CRL");
    match all.is_empty() {
        true => Err(e),
        false => Ok(all),
    }
}

/// Reads blocks until there is no more.
fn read_all<T>(text: &[u8], read: impl Fn(&Bio) -> Option<T>) -> Vec<T> {
    err::clear();
    let mut out = Vec::new();
    if let Some(bio) = Bio::of_bytes(text) {
        while let Some(item) = read(&bio) {
            out.push(item);
        }
    }
    out
}

// ---- SPKAC ----

owned!(Spki(c::NETSCAPE_SPKI), c::NETSCAPE_SPKI_free);

/// A signed public key and challenge, in base64.
fn spkac(text: &[u8]) -> Option<Spki> {
    err::clear();
    let end = text
        .iter()
        .rposition(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))?;
    let text = text.get(..=end)?;
    // SAFETY: the slice goes with its length; the result is ours.
    unsafe {
        Spki::of(c::NETSCAPE_SPKI_b64_decode(
            text.as_ptr().cast(),
            text.len() as _,
        ))
    }
}

fn spkac_key(spki: &Spki) -> Option<Evp> {
    // SAFETY: a live object; the key is ours.
    unsafe { Evp::of(c::NETSCAPE_SPKI_get_pubkey(spki.ptr())) }
}

/// `Certificate.verifySpkac`.
pub fn verify_spkac(text: &[u8]) -> bool {
    let is_right = spkac(text).is_some_and(|spki| {
        let key = spkac_key(&spki);
        // SAFETY: live objects.
        key.is_some_and(|key| unsafe { c::NETSCAPE_SPKI_verify(spki.ptr(), key.ptr()) } > 0)
    });
    err::clear();
    is_right
}

/// `Certificate.exportPublicKey`: a PEM text.
pub fn spkac_public_key(text: &[u8]) -> Option<Vec<u8>> {
    let key = spkac(text).and_then(|spki| spkac_key(&spki));
    let out = key
        .and_then(Pkey::of_evp)
        .and_then(|key| key.write_public(crate::key::Encoding::Spki, true).ok());
    err::clear();
    out
}

/// `Certificate.exportChallenge`.
pub fn spkac_challenge(text: &[u8]) -> Option<Vec<u8>> {
    let spki = spkac(text);
    err::clear();
    let spki = spki?;
    // SAFETY: a live object with its parts; the text is ours to free.
    unsafe {
        let challenge = (*(*spki.ptr()).spkac).challenge;
        let mut text: *mut u8 = std::ptr::null_mut();
        let len = c::ASN1_STRING_to_UTF8(&raw mut text, challenge.cast());
        let len = usize::try_from(len).ok()?;
        let out = slice(text, len).to_vec();
        c::OPENSSL_free(text.cast());
        Some(out)
    }
}

/// The names of the errors of a check (`X509_verify_cert_error_string`).
pub(super) fn verify_text(code: c_int) -> &'static str {
    // SAFETY: a table of the library.
    unsafe { fixed_text(c::X509_verify_cert_error_string(code as _)) }.unwrap_or_default()
}

/// A NUL-terminated wiped copy of a passphrase. `None`: it has a zero byte inside.
pub(super) fn c_passphrase(text: &[u8]) -> Option<Wiped> {
    if text.contains(&0) {
        return None;
    }
    let mut out = Wiped::new(text.len() + 1);
    out.get_mut(..text.len())?.copy_from_slice(text);
    Some(out)
}
