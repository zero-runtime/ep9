// Ported for ep9 from Node.js src/crypto/crypto_keys.cc (v24.22.1).

//! An asymmetric key: one `EVP_PKEY`, its parts, and its forms as bytes.

use std::ffi::{CString, c_int};
use std::sync::OnceLock;

use super::bn::{self, Bn, BnCtx};
use super::cipher::Cipher;
use super::err::{OsslError, peek};
use super::{Bio, Passphrase, c, der, err, give_passphrase, long, slice};
use crate::der as own;
use crate::digest::Alg;
use crate::key::{Curve, Encoding, KeyType, Pss, ReadError};
use crate::wiped::Wiped;

owned!(Evp(c::EVP_PKEY), c::EVP_PKEY_free);
owned!(Rsa(c::RSA), c::RSA_free);
owned!(EcKey(c::EC_KEY), c::EC_KEY_free);
owned!(EcPoint(c::EC_POINT), c::EC_POINT_free);
owned!(Dh(c::DH), c::DH_free);
owned!(Pkcs8(c::PKCS8_PRIV_KEY_INFO), c::PKCS8_PRIV_KEY_INFO_free);

/// A public key, or a private key with its public part. It never changes.
pub(crate) struct Pkey {
    p: Evp,
    kind: KeyType,
    /// The limits of an RSA-PSS key. aws-lc has the type too, but it does not give these values back and it cannot
    /// write such a key. So the `EVP_PKEY` is a plain RSA key, and we read, write and check the limits.
    pss: Option<Pss>,
    /// The bytes of the point of an EC key, from their first read on.
    point: OnceLock<Vec<u8>>,
}

// SAFETY: aws-lc counts the references of a key with atomics and takes a lock for the parts that an RSA key makes
// later (`RSA.lock`); "the functions are safe to call concurrently" as long as nothing changes the key, and after
// `Pkey` is made nothing does.
unsafe impl Send for Pkey {}
// SAFETY: as above.
unsafe impl Sync for Pkey {}

impl Clone for Pkey {
    /// The same key, counted once more.
    fn clone(&self) -> Pkey {
        // SAFETY: a live key; the new reference is the new value's.
        unsafe { c::EVP_PKEY_up_ref(self.ptr()) };
        Pkey {
            p: Evp(self.p.0),
            kind: self.kind,
            pss: self.pss,
            point: self.point.clone(),
        }
    }
}

/// Whether the numbers of a private RSA key are good for the library: n and e as `RSA_check_key` wants them, n = p * q,
/// and the others below their modulus. `RSA_check_key` divides 4 times more, in constant time, to see that d, dp and dq
/// belong to e: 100 us for 2048 bits, a fifth of a signature, and a program that signs with PEM text reads the key each
/// time. OpenSSL, and so node, has no such check. With a wrong d a signature fails: the library compares the e-th power
/// of each result with the input before it gives it (`rsa_default_private_transform`).
///
/// # Safety
/// `rsa` is a live key with all 8 numbers.
unsafe fn is_sound(rsa: *const c::RSA) -> bool {
    // SAFETY: the rule of this function; `n` and the other numbers live as long as the key; the 2 new objects are ours.
    unsafe {
        let [n, e, d] = [c::RSA_get0_n(rsa), c::RSA_get0_e(rsa), c::RSA_get0_d(rsa)];
        let [p, q] = [c::RSA_get0_p(rsa), c::RSA_get0_q(rsa)];
        let [dp, dq, qi] = [
            c::RSA_get0_dmp1(rsa),
            c::RSA_get0_dmq1(rsa),
            c::RSA_get0_iqmp(rsa),
        ];
        let below = |a, b| c::BN_cmp(a, b) < 0;
        let is_odd = |a| c::BN_is_odd(a) == 1;
        let is_public_good = (1024..=8192).contains(&c::BN_num_bits(n))
            && (2..=33).contains(&c::BN_num_bits(e))
            && is_odd(n)
            && is_odd(e);
        let (Some(product), Some(ctx)) = (Bn::of(c::BN_new()), BnCtx::of(c::BN_CTX_new())) else {
            return false;
        };
        is_public_good
            && is_odd(p)
            && is_odd(q)
            && [p, q, d].into_iter().all(|a| below(a, n))
            && below(dp, p)
            && below(dq, q)
            && below(qi, p)
            && ![d, dp, dq, qi].into_iter().any(|a| c::BN_is_zero(a) == 1)
            && c::BN_mul(product.ptr(), p, q, ctx.ptr()) == 1
            && c::BN_cmp(product.ptr(), n) == 0
    }
}

/// Parts of a key, by the letters of a JWK.
pub type Parts = Vec<(&'static str, Wiped)>;

impl Pkey {
    pub(crate) fn ptr(&self) -> *mut c::EVP_PKEY {
        self.p.ptr()
    }

    pub(crate) fn kind(&self) -> KeyType {
        self.kind
    }

    pub(crate) fn pss(&self) -> Option<Pss> {
        self.pss
    }

    /// `None`: a kind of key that node does not know.
    pub(crate) fn of_evp(p: Evp) -> Option<Pkey> {
        super::cpu::widen();
        // SAFETY: a live key.
        let kind = unsafe {
            match c::EVP_PKEY_id(p.ptr()) {
                c::EVP_PKEY_RSA => KeyType::Rsa,
                c::EVP_PKEY_RSA_PSS => return Pkey::of_pss(&p),
                c::EVP_PKEY_DSA => KeyType::Dsa,
                c::EVP_PKEY_DH => KeyType::Dh,
                c::EVP_PKEY_EC => KeyType::Ec,
                c::EVP_PKEY_ED25519 => KeyType::Ed25519,
                c::EVP_PKEY_X25519 => KeyType::X25519,
                c::EVP_PKEY_KEM => KeyType::of_nid(c::EVP_PKEY_kem_get_type(p.ptr()))?,
                c::EVP_PKEY_PQDSA => KeyType::of_nid(c::EVP_PKEY_pqdsa_get_type(p.ptr()))?,
                _ => return None,
            }
        };
        Some(Pkey {
            p,
            kind,
            pss: None,
            point: OnceLock::new(),
        })
    }

    /// The same RSA key with limits for PSS.
    pub(crate) fn with_pss(self, pss: Option<Pss>) -> Pkey {
        Pkey {
            kind: KeyType::RsaPss,
            pss,
            ..self
        }
    }

    /// An RSA-PSS key of aws-lc as a plain RSA key with its limits.
    fn of_pss(key: &Evp) -> Option<Pkey> {
        let (mut hash, mut mgf1, mut salt) = (std::ptr::null(), std::ptr::null(), 0);
        // SAFETY: live objects; the context gives its tables and a number; `set1` counts the key once more.
        let p = unsafe {
            let ctx = super::sign::Ctx::of(c::EVP_PKEY_CTX_new(key.ptr(), std::ptr::null_mut()))?;
            let is_read = c::EVP_PKEY_verify_init(ctx.ptr()) == 1
                && c::EVP_PKEY_CTX_get_signature_md(ctx.ptr(), &raw mut hash) == 1
                && c::EVP_PKEY_CTX_get_rsa_mgf1_md(ctx.ptr(), &raw mut mgf1) == 1
                && c::EVP_PKEY_CTX_get_rsa_pss_saltlen(ctx.ptr(), &raw mut salt) == 1;
            let p = Evp::of(c::EVP_PKEY_new()).filter(|_| is_read)?;
            (c::EVP_PKEY_set1_RSA(p.ptr(), c::EVP_PKEY_get0_RSA(key.ptr())) == 1).then_some(p)?
        };
        let pss = match hash.is_null() {
            true => None,
            false => Some(Pss {
                hash: Alg::of_evp(hash)?,
                mgf1: Alg::of_evp(mgf1)?,
                salt: u32::try_from(salt).ok()?,
            }),
        };
        Some(Pkey::of_evp(p)?.with_pss(pss))
    }

    fn rsa(&self) -> Option<*mut c::RSA> {
        if !matches!(self.kind, KeyType::Rsa | KeyType::RsaPss) {
            return None;
        }
        // SAFETY: a live key. Not null for the 2 kinds of RSA.
        let rsa = unsafe { c::EVP_PKEY_get0_RSA(self.ptr()) };
        (!rsa.is_null()).then_some(rsa)
    }

    fn ec(&self) -> Option<*mut c::EC_KEY> {
        if self.kind != KeyType::Ec {
            return None;
        }
        // SAFETY: a live key.
        let ec = unsafe { c::EVP_PKEY_get0_EC_KEY(self.ptr()) };
        (!ec.is_null()).then_some(ec)
    }

    pub(crate) fn dh(&self) -> Option<*mut c::DH> {
        if self.kind != KeyType::Dh {
            return None;
        }
        // SAFETY: a live key.
        let dh = unsafe { c::EVP_PKEY_get0_DH(self.ptr()) };
        (!dh.is_null()).then_some(dh)
    }

    pub(crate) fn bits(&self) -> usize {
        // SAFETY: a live key.
        usize::try_from(unsafe { c::EVP_PKEY_bits(self.ptr()) }).unwrap_or(0)
    }

    /// The longest result of the key: a signature, a block of RSA.
    pub(crate) fn size(&self) -> usize {
        // SAFETY: a live key.
        usize::try_from(unsafe { c::EVP_PKEY_size(self.ptr()) }).unwrap_or(0)
    }

    /// The private number of an RSA key, with zeros in front up to `len` bytes.
    pub(crate) fn rsa_exponent(&self, len: usize) -> Option<Wiped> {
        // SAFETY: a live key; the number lives as long as the key.
        unsafe { bn::bytes(c::RSA_get0_d(self.rsa()?), len) }
    }

    pub(crate) fn same_public(&self, other: &Pkey) -> bool {
        // SAFETY: live keys.
        let same = unsafe { c::EVP_PKEY_cmp(self.ptr(), other.ptr()) };
        err::clear();
        self.kind == other.kind && same == 1 && self.pss == other.pss
    }

    pub(crate) fn curve(&self) -> Option<Curve> {
        // SAFETY: a live key and its group.
        unsafe {
            let group = c::EC_KEY_get0_group(self.ec()?);
            Curve::of_nid(c::EC_GROUP_get_curve_name(group))
        }
    }

    /// The bits of the number q of a DSA key.
    pub(crate) fn divisor_bits(&self) -> Option<usize> {
        if self.kind != KeyType::Dsa {
            return None;
        }
        // SAFETY: a live key and its number.
        unsafe {
            let q = c::DSA_get0_q(c::EVP_PKEY_get0_DSA(self.ptr()));
            (!q.is_null()).then(|| bn::bits(q))
        }
    }

    /// The parts of an RSA key: n, e, and of a private key d, p, q, dp, dq, qi.
    pub(crate) fn rsa_parts(&self, is_private: bool) -> Option<Parts> {
        let rsa = self.rsa()?;
        let mut out = Parts::new();
        // SAFETY: a live key; the numbers live as long as it, and are copied here.
        unsafe {
            out.push(("n", bn::bytes(c::RSA_get0_n(rsa), 1)?));
            out.push(("e", bn::bytes(c::RSA_get0_e(rsa), 1)?));
            if is_private {
                let none = std::ptr::null();
                let (mut p, mut q, mut dp, mut dq, mut qi) = (none, none, none, none, none);
                c::RSA_get0_factors(rsa, &raw mut p, &raw mut q);
                c::RSA_get0_crt_params(rsa, &raw mut dp, &raw mut dq, &raw mut qi);
                out.push(("d", bn::bytes(c::RSA_get0_d(rsa), 1)?));
                for (name, n) in [("p", p), ("q", q), ("dp", dp), ("dq", dq), ("qi", qi)] {
                    out.push((name, bn::bytes(n, 1)?));
                }
            }
        }
        Some(out)
    }

    /// An RSA key of its parts: n, e, and for a private key d, p, q, dp, dq, qi.
    pub(crate) fn new_rsa(public: [&[u8]; 2], private: Option<[&[u8]; 6]>) -> Option<Pkey> {
        err::clear();
        let [n, e] = public.map(Bn::from_bytes);
        let (n, e) = (n?, e?);
        // SAFETY: live objects; a `set0` function that gives 1 owns its numbers, and only then they are released.
        let p = unsafe {
            let rsa = Rsa::of(c::RSA_new())?;
            let r = rsa.ptr();
            let d = match private {
                Some([d, ..]) => Some(Bn::from_bytes(d)?),
                None => None,
            };
            let d_ptr = d.as_ref().map_or(std::ptr::null_mut(), Bn::ptr);
            if c::RSA_set0_key(r, n.ptr(), e.ptr(), d_ptr) != 1 {
                return None;
            }
            n.release();
            e.release();
            d.map(Bn::release);
            if let Some([_, p, q, dp, dq, qi]) = private {
                let (p, q) = (Bn::from_bytes(p)?, Bn::from_bytes(q)?);
                if c::RSA_set0_factors(r, p.ptr(), q.ptr()) != 1 {
                    return None;
                }
                p.release();
                q.release();
                let (dp, dq, qi) = (
                    Bn::from_bytes(dp)?,
                    Bn::from_bytes(dq)?,
                    Bn::from_bytes(qi)?,
                );
                if c::RSA_set0_crt_params(r, dp.ptr(), dq.ptr(), qi.ptr()) != 1 {
                    return None;
                }
                dp.release();
                dq.release();
                qi.release();
            }
            if !(private.is_some() && is_sound(r)) && c::RSA_check_key(r) != 1 {
                return None;
            }
            let p = Evp::of(c::EVP_PKEY_new())?;
            (c::EVP_PKEY_set1_RSA(p.ptr(), r) == 1).then_some(p)?
        };
        Pkey::of_evp(p)
    }

    /// The private RSA key in `input`, when it is plain DER of PKCS1 or PKCS8 or a PEM block with one. `None` for all
    /// others, also for a key with a fault: the functions of the library find its error. See [`is_sound`].
    fn plain_rsa(input: &[u8], format: Encoding, is_pem: bool) -> Option<Pkey> {
        use own::{INTEGER, NULL, OCTETS, OID, SEQUENCE};
        let block;
        let (mut input, is_pkcs8) = match (is_pem, format) {
            (true, _) => {
                let start = input.trim_ascii_start();
                let is_pkcs8 = start.starts_with(b"-----BEGIN PRIVATE KEY-----");
                let name = match is_pkcs8 {
                    true => c"PRIVATE KEY",
                    false if start.starts_with(b"-----BEGIN RSA PRIVATE KEY-----") => {
                        c"RSA PRIVATE KEY"
                    }
                    false => return None,
                };
                block = pem_block(input, name, &Passphrase(None))?;
                (own::Reader(&block), is_pkcs8)
            }
            (false, Encoding::Pkcs1) => (own::Reader(input), false),
            (false, Encoding::Pkcs8) => (own::Reader(input), true),
            _ => return None,
        };
        let is_zero = |r: &mut own::Reader<'_>| r.take(INTEGER) == Some(&[0]);
        let mut key = input.enter(SEQUENCE).filter(|_| input.0.is_empty())?;
        if is_pkcs8 {
            is_zero(&mut key).then_some(())?;
            let mut alg = key.enter(SEQUENCE)?;
            alg.take(OID).filter(|oid| *oid == own::RSA)?;
            alg.take(NULL)
                .filter(|v| v.is_empty() && alg.0.is_empty())?;
            let mut octets = own::Reader(key.take(OCTETS).filter(|_| key.0.is_empty())?);
            key = octets.enter(SEQUENCE).filter(|_| octets.0.is_empty())?;
        }
        is_zero(&mut key).then_some(())?;
        let mut numbers: [&[u8]; 8] = [&[]; 8];
        for n in &mut numbers {
            *n = key.number()?;
        }
        let [n, e, d, p, q, dp, dq, qi] = numbers;
        key.0.is_empty().then_some(())?;
        Pkey::new_rsa([n, e], Some([d, p, q, dp, dq, qi]))
    }

    pub(crate) fn of_ec(ec: &EcKey) -> Option<Pkey> {
        // SAFETY: live objects; `set1` counts the key once more.
        let p = unsafe {
            let p = Evp::of(c::EVP_PKEY_new())?;
            (c::EVP_PKEY_set1_EC_KEY(p.ptr(), ec.ptr()) == 1).then_some(p)?
        };
        Pkey::of_evp(p)
    }

    pub(crate) fn of_dh(dh: Dh) -> Option<Pkey> {
        // SAFETY: live objects; `assign` owns the DH when it gives 1.
        let p = unsafe {
            let p = Evp::of(c::EVP_PKEY_new())?;
            (c::EVP_PKEY_assign_DH(p.ptr(), dh.ptr()) == 1).then_some(p)?
        };
        dh.release();
        Pkey::of_evp(p)
    }

    /// A public key of x and y, or a private key with d too.
    pub(crate) fn new_ec(curve: Curve, x: &[u8], y: &[u8], d: Option<&[u8]>) -> Option<Pkey> {
        let (x, y) = (Bn::from_bytes(x)?, Bn::from_bytes(y)?);
        // SAFETY: live objects.
        unsafe {
            let ec = EcKey::of(c::EC_KEY_new_by_curve_name(curve.nid()))?;
            if c::EC_KEY_set_public_key_affine_coordinates(ec.ptr(), x.ptr(), y.ptr()) != 1 {
                err::clear();
                return None;
            }
            if let Some(d) = d {
                let d = Bn::from_bytes(d)?;
                if c::EC_KEY_set_private_key(ec.ptr(), d.ptr()) != 1
                    || c::EC_KEY_check_key(ec.ptr()) != 1
                {
                    err::clear();
                    return None;
                }
            }
            Pkey::of_ec(&ec)
        }
    }

    /// The x and the y of an EC key, each with the size of the field.
    pub(crate) fn ec_point(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        let point = self.whole_point()?;
        let (x, y) = point.get(1..)?.split_at_checked(point.len() / 2)?;
        Some((x.to_vec(), y.to_vec()))
    }

    /// The point of an EC key as bytes.
    pub(crate) fn ec_public(&self, is_compressed: bool) -> Option<Vec<u8>> {
        let point = self.whole_point()?;
        if !is_compressed {
            return Some(point.to_vec());
        }
        // (SEC 1, 2.3.3: x, and in the first byte if y is odd)
        let (x, y) = point.get(1..)?.split_at_checked(point.len() / 2)?;
        let mut out = vec![2 + (y.last()? & 1)];
        out.extend_from_slice(x);
        Some(out)
    }

    /// The point of an EC key with both numbers. The library keeps a point as a fraction, and each read divides: 15 us
    /// for secp256k1. So the first read keeps the bytes.
    fn whole_point(&self) -> Option<&[u8]> {
        if let Some(point) = self.point.get() {
            return Some(point);
        }
        let point = self.read_point()?;
        Some(self.point.get_or_init(|| point))
    }

    fn read_point(&self) -> Option<Vec<u8>> {
        let ec = self.ec()?;
        // SAFETY: a live key, its group and its point.
        unsafe {
            point_bytes(
                c::EC_KEY_get0_group(ec),
                c::EC_KEY_get0_public_key(ec),
                false,
            )
        }
    }

    /// The number of a private EC key, with the size of the order.
    pub(crate) fn ec_private(&self) -> Option<Wiped> {
        let ec = self.ec()?;
        // SAFETY: a live key, its group and its number.
        unsafe {
            let order = c::EC_GROUP_get0_order(c::EC_KEY_get0_group(ec));
            bn::bytes(c::EC_KEY_get0_private_key(ec), bn::bits(order).div_ceil(8))
        }
    }

    /// The raw bytes of a public key of the other kinds.
    pub(crate) fn raw_public(&self) -> Option<Vec<u8>> {
        if !self.kind.has_raw() {
            return None;
        }
        // SAFETY: the function takes null for "how many", then writes that many.
        unsafe {
            let mut len = 0usize;
            if c::EVP_PKEY_get_raw_public_key(self.ptr(), std::ptr::null_mut(), &raw mut len) != 1 {
                return None;
            }
            let mut out = vec![0u8; len];
            let done = c::EVP_PKEY_get_raw_public_key(self.ptr(), out.as_mut_ptr(), &raw mut len);
            err::clear();
            (done == 1).then_some(out)
        }
    }

    /// The raw bytes of a private key: Ed25519 and X25519 only.
    pub(crate) fn raw_private(&self) -> Option<Wiped> {
        if !matches!(self.kind, KeyType::Ed25519 | KeyType::X25519) {
            return None;
        }
        let mut out = Wiped::new(32);
        let mut len = 32usize;
        // SAFETY: `out` has `len` bytes.
        let done =
            unsafe { c::EVP_PKEY_get_raw_private_key(self.ptr(), out.as_mut_ptr(), &raw mut len) };
        err::clear();
        (done == 1 && len == 32).then_some(out)
    }

    /// The seed of an ML-KEM or ML-DSA key. `None`: the key was made without one.
    pub(crate) fn seed(&self) -> Option<Wiped> {
        let len = self.kind.seed_len()?;
        let (mut out, mut wrote) = (Wiped::new(len), len);
        // SAFETY: a live key; `out` has `wrote` bytes.
        let done =
            unsafe { c::EVP_PKEY_get_private_seed(self.ptr(), out.as_mut_ptr(), &raw mut wrote) };
        err::clear();
        if done == 1 && wrote == len {
            return Some(out);
        }
        // (the DER form ends with the seed, and has it only when the key has one)
        let der = self.pkcs8().ok()?;
        let mut private = own::Reader(&der).enter(own::SEQUENCE)?;
        private.number()?;
        private.take(own::SEQUENCE)?;
        let seed = private.enter(own::OCTETS)?.take(0x80)?;
        (seed.len() == len).then(|| seed.into())
    }

    /// A public key of raw bytes, for the kinds that have them.
    pub(crate) fn from_raw_public(kind: KeyType, bytes: &[u8]) -> Option<Pkey> {
        err::clear();
        let (p, n) = (bytes.as_ptr(), bytes.len());
        // SAFETY: the slice goes with its length; the result is ours.
        let key = unsafe {
            Evp::of(match kind {
                KeyType::Ed25519 | KeyType::X25519 => {
                    c::EVP_PKEY_new_raw_public_key(kind.nid(), std::ptr::null_mut(), p, n)
                }
                _ if kind.is_kem() => c::EVP_PKEY_kem_new_raw_public_key(kind.nid(), p, n),
                _ if kind.is_ml_dsa() => c::EVP_PKEY_pqdsa_new_raw_public_key(kind.nid(), p, n),
                _ => return None,
            })
        };
        let key = key.and_then(Pkey::of_evp);
        err::clear();
        key
    }

    /// A private key of raw bytes: Ed25519 and X25519.
    pub(crate) fn from_raw_private(kind: KeyType, bytes: &[u8]) -> Option<Pkey> {
        if !matches!(kind, KeyType::Ed25519 | KeyType::X25519) {
            return None;
        }
        let none = std::ptr::null_mut();
        // SAFETY: the slice goes with its length; the result is ours.
        let key = unsafe {
            Evp::of(c::EVP_PKEY_new_raw_private_key(
                kind.nid(),
                none,
                bytes.as_ptr(),
                bytes.len(),
            ))
        };
        err::clear();
        Pkey::of_evp(key?)
    }

    /// A private ML-KEM or ML-DSA key of its seed.
    pub(crate) fn from_seed(kind: KeyType, seed: &[u8]) -> Option<Pkey> {
        if kind.seed_len()? != seed.len() {
            return None;
        }
        let id = own::value(own::SEQUENCE, &[&own::value(own::OID, &[kind.oid()?])]);
        let key = Wiped::from(own::value(0x80, &[seed]));
        let key = Wiped::from(own::value(own::OCTETS, &[&key]));
        let der = Wiped::from(own::value(own::SEQUENCE, &[&[2, 1, 0], &id, &key]));
        Pkey::from_pkcs8(&der).ok()
    }

    /// `DH_get0_pqg` and the 2 keys: p, g, the public key, the private key.
    pub(crate) fn dh_parts(&self) -> Option<[Option<Wiped>; 4]> {
        let dh = self.dh()?;
        // SAFETY: a live key and its numbers, which are copied.
        unsafe {
            Some([
                bn::bytes(c::DH_get0_p(dh), 1),
                bn::bytes(c::DH_get0_g(dh), 1),
                bn::bytes(c::DH_get0_pub_key(dh), 1),
                bn::bytes(c::DH_get0_priv_key(dh), 1),
            ])
        }
    }

    // ---- reading ----

    /// The key in the PKCS8 bytes `der`, which have no passphrase.
    fn from_pkcs8(der: &[u8]) -> Result<Pkey, ReadError> {
        err::clear();
        let mut at = der.as_ptr();
        let len = long(der.len()).ok_or(ReadError::failed())?;
        // SAFETY: `at` points to `len` bytes; the results are ours.
        unsafe {
            let info = Pkcs8::of(c::d2i_PKCS8_PRIV_KEY_INFO(
                std::ptr::null_mut(),
                &raw mut at,
                len,
            ))
            .ok_or_else(ReadError::failed)?;
            Pkey::of_info(&info, Some(der))
        }
    }

    /// # Safety
    /// `info` is a live object.
    unsafe fn of_info(info: &Pkcs8, der: Option<&[u8]>) -> Result<Pkey, ReadError> {
        // SAFETY: a live object; the result is ours.
        let key = unsafe { Evp::of(c::EVP_PKCS82PKEY(info.ptr())) };
        let bytes;
        let der = match der {
            Some(der) => der,
            None => {
                // SAFETY: as above.
                let info = unsafe { self::der(|out| c::i2d_PKCS8_PRIV_KEY_INFO(info.ptr(), out)) };
                bytes = Wiped::from(info.unwrap_or_default());
                &bytes
            }
        };
        let failed = ReadError::failed();
        match key {
            Some(key) => Pkey::of_evp(key).ok_or_else(ReadError::failed),
            // (aws-lc reads no private DH key)
            None => dh_of_pkcs8(der).ok_or(failed),
        }
    }

    /// node: `TryParsePrivateKey`.
    pub(crate) fn read_private(
        input: &[u8],
        format: Encoding,
        is_pem: bool,
        passphrase: Option<&[u8]>,
    ) -> Result<Pkey, ReadError> {
        err::clear();
        let pass = Passphrase(passphrase);
        // What the error queue says after a read: an error there wins over a key.
        let check = |key: Option<Evp>| {
            let code = peek();
            if code != 0 {
                let is_asked = err::parts(code) == (c::ERR_LIB_PEM, c::PEM_R_BAD_PASSWORD_READ);
                if is_asked && passphrase.is_none() {
                    err::clear();
                    return Err(ReadError::NeedPassphrase);
                }
                return Err(ReadError::failed());
            }
            key.ok_or_else(ReadError::failed)
        };
        if let Some(key) = Pkey::plain_rsa(input, format, is_pem) {
            return Ok(key);
        }
        err::clear();
        let bio = Bio::of_bytes(input).ok_or_else(ReadError::failed)?;
        let none: *mut std::ffi::c_void = std::ptr::null_mut();
        if !is_pem && format == Encoding::Pkcs8 && !is_encrypted_pkcs8(input) {
            return Pkey::from_pkcs8(input);
        }
        // SAFETY: live objects; `pass` lives for the calls, which call `give_passphrase` with it; the results are ours.
        let key = unsafe {
            let give: c::pem_password_cb = Some(give_passphrase);
            let key = match (is_pem, format) {
                (true, _) => c::PEM_read_bio_PrivateKey(bio.ptr(), none.cast(), give, pass.ptr()),
                (false, Encoding::Pkcs8) => {
                    c::d2i_PKCS8PrivateKey_bio(bio.ptr(), none.cast(), give, pass.ptr())
                }
                (false, Encoding::Pkcs1 | Encoding::Sec1) => {
                    c::d2i_PrivateKey_bio(bio.ptr(), none.cast())
                }
                (false, Encoding::Spki) => none.cast(),
            };
            Evp::of(key)
        };
        let is_wrong = err::parts(peek()) == (c::ERR_LIB_CIPHER, c::CIPHER_R_BAD_DECRYPT);
        // (the error of the first try, if the second one fails too)
        let first = match check(key) {
            Ok(key) => return Pkey::of_evp(key).ok_or_else(ReadError::failed),
            Err(first) => first,
        };
        // A key that aws-lc does not read, or whose cipher it does not know: once more, by its PKCS8 bytes. Not after a
        // wrong passphrase: each try costs all rounds of its PBKDF2.
        if !is_wrong && let Some(der) = pkcs8_of(input, is_pem, &pass) {
            err::clear();
            if let Ok(key) = Pkey::from_pkcs8(&der) {
                return Ok(key);
            }
        }
        err::clear();
        Err(first)
    }

    /// The private key of a PEM text, or of DER bytes, as the bytes of PKCS8. An error is the first one of the library, as
    /// in `SecureContext::SetKey` of node.
    pub(crate) fn pkcs8_of_text(
        input: &[u8],
        passphrase: Option<&[u8]>,
    ) -> Result<Wiped, OsslError> {
        err::clear();
        let fail = || OsslError::first("PEM_read_bio_PrivateKey");
        let bio = Bio::of_bytes(input).ok_or_else(fail)?;
        let pass = Passphrase(passphrase);
        let give: c::pem_password_cb = Some(give_passphrase);
        let none = std::ptr::null_mut();
        // SAFETY: live objects; `pass` lives for the call, which calls `give_passphrase` with it; the result is ours.
        let key = unsafe {
            Evp::of(c::PEM_read_bio_PrivateKey(
                bio.ptr(),
                none,
                give,
                pass.ptr(),
            ))
        };
        if let Some(key) = key.and_then(Pkey::of_evp) {
            return key.pkcs8();
        }
        let is_wrong = err::parts(peek()) == (c::ERR_LIB_CIPHER, c::CIPHER_R_BAD_DECRYPT);
        let first = fail();
        // (DER, and the keys that aws-lc does not read. Not after a wrong passphrase: see `read_private`)
        if !is_wrong {
            let is_pem = input.first() != Some(&own::SEQUENCE);
            let key = Pkey::read_private(input, Encoding::Pkcs8, is_pem, passphrase);
            let key = match key {
                Err(_) if !is_pem => Pkey::read_private(input, Encoding::Pkcs1, false, None),
                key => key,
            };
            err::clear();
            if let Ok(key) = key {
                return key.pkcs8();
            }
        }
        Err(first)
    }

    /// The public key in the SPKI bytes `der`.
    pub(crate) fn from_spki(der: &[u8]) -> Option<Pkey> {
        let mut at = der.as_ptr();
        let len = long(der.len())?;
        // SAFETY: `at` points to `len` bytes; the result is ours.
        let key = unsafe { Evp::of(c::d2i_PUBKEY(std::ptr::null_mut(), &raw mut at, len)) };
        Pkey::of_evp(key?)
    }

    fn from_rsa_public(der: &[u8]) -> Option<Pkey> {
        let mut at = der.as_ptr();
        let len = long(der.len())?;
        // SAFETY: `at` points to `len` bytes; the results are ours; `set1` counts the key once more.
        unsafe {
            let rsa = Rsa::of(c::d2i_RSAPublicKey(std::ptr::null_mut(), &raw mut at, len))?;
            let p = Evp::of(c::EVP_PKEY_new())?;
            (c::EVP_PKEY_set1_RSA(p.ptr(), rsa.ptr()) == 1)
                .then_some(p)
                .and_then(Pkey::of_evp)
        }
    }

    /// node: `TryParsePublicKey` with DER.
    pub(crate) fn read_public_der(input: &[u8], format: Encoding) -> Result<Pkey, ReadError> {
        err::clear();
        match format {
            Encoding::Pkcs1 => Pkey::from_rsa_public(input),
            Encoding::Spki => Pkey::from_spki(input),
            _ => None,
        }
        .ok_or_else(ReadError::failed)
    }

    /// node: `TryParsePublicKeyPEM`: SPKI, PKCS1, then a certificate.
    pub(crate) fn read_public_pem(input: &[u8]) -> Result<Pkey, ReadError> {
        type Read = fn(&[u8]) -> Option<Pkey>;
        let ways: [(&std::ffi::CStr, Read); 3] = [
            (c"PUBLIC KEY", Pkey::from_spki),
            (c"RSA PUBLIC KEY", Pkey::from_rsa_public),
            (c"CERTIFICATE", |der| {
                super::x509::Cert::from_der(der).ok()?.public_key()
            }),
        ];
        for (name, read) in ways {
            err::clear();
            let Some(der) = pem_block(input, name, &Passphrase(None)) else {
                if err::parts(peek()) == (c::ERR_LIB_PEM, c::PEM_R_NO_START_LINE) {
                    continue;
                }
                return Err(ReadError::failed());
            };
            return read(&der).ok_or_else(ReadError::failed);
        }
        err::clear();
        Err(ReadError::NotRecognized)
    }

    // ---- writing ----

    /// The SPKI bytes.
    pub(crate) fn spki(&self) -> Result<Vec<u8>, OsslError> {
        err::clear();
        if self.kind == KeyType::RsaPss {
            let key = self.rsa_public().ok_or_else(failed_to_encode)?;
            let id = pss_id(self.pss);
            let key = own::value(own::BITS, &[&[0], &key]);
            return Ok(own::value(own::SEQUENCE, &[&id, &key]));
        }
        // SAFETY: a live key.
        unsafe { der(|out| c::i2d_PUBKEY(self.ptr(), out)) }.ok_or_else(failed_to_encode)
    }

    /// The PKCS1 bytes of the public key.
    pub(crate) fn rsa_public(&self) -> Option<Vec<u8>> {
        let rsa = self.rsa()?;
        // SAFETY: a live key.
        unsafe { der(|out| c::i2d_RSAPublicKey(rsa, out)) }
    }

    /// The PKCS1 bytes of the private key.
    fn rsa_private(&self) -> Option<Wiped> {
        let rsa = self.rsa()?;
        // SAFETY: a live key.
        unsafe { der(|out| c::i2d_RSAPrivateKey(rsa, out)) }.map(Wiped::from)
    }

    /// The PKCS8 bytes.
    pub(crate) fn pkcs8(&self) -> Result<Wiped, OsslError> {
        err::clear();
        let own_form = |id: &[u8], key: &[u8]| {
            let key = Wiped::from(own::value(own::OCTETS, &[key]));
            Wiped::from(own::value(own::SEQUENCE, &[&[2, 1, 0], id, &key]))
        };
        match self.kind {
            KeyType::RsaPss => {
                let key = self.rsa_private().ok_or_else(failed_to_encode)?;
                Ok(own_form(&pss_id(self.pss), &key))
            }
            KeyType::Dh => {
                let parts = self.dh_parts().ok_or_else(failed_to_encode)?;
                let [Some(p), Some(g), _, Some(x)] = parts else {
                    return Err(failed_to_encode());
                };
                let params = own::value(own::SEQUENCE, &[&own::number(&p), &own::number(&g)]);
                let id = own::value(own::OID, &[own::DH]);
                let id = own::value(own::SEQUENCE, &[&id, &params]);
                Ok(own_form(&id, &Wiped::from(own::number(&x))))
            }
            // SAFETY: a live key; the result is ours.
            _ => unsafe {
                let info = Pkcs8::of(c::EVP_PKEY2PKCS8(self.ptr())).ok_or_else(failed_to_encode)?;
                der(|out| c::i2d_PKCS8_PRIV_KEY_INFO(info.ptr(), out))
                    .map(Wiped::from)
                    .ok_or_else(failed_to_encode)
            },
        }
    }

    /// node: `writePublicKey`.
    pub(crate) fn write_public(
        &self,
        format: Encoding,
        is_pem: bool,
    ) -> Result<Vec<u8>, OsslError> {
        let (der, name) = match format {
            Encoding::Pkcs1 => (
                self.rsa_public().ok_or_else(failed_to_encode)?,
                c"RSA PUBLIC KEY",
            ),
            _ => (self.spki()?, c"PUBLIC KEY"),
        };
        match is_pem {
            true => pem(name, &der).ok_or_else(failed_to_encode),
            false => Ok(der),
        }
    }

    /// node: `writePrivateKey`. `secret`: the name of a cipher and a passphrase.
    pub(crate) fn write_private(
        &self,
        format: Encoding,
        is_pem: bool,
        secret: Option<(&str, &[u8])>,
    ) -> Result<Wiped, OsslError> {
        err::clear();
        let bio = Bio::empty().ok_or_else(failed_to_encode)?;
        let secret = match secret {
            Some((name, pass)) => Some((
                Cipher::for_keys(name).ok_or_else(failed_to_encode)?,
                pass,
                c_int::try_from(pass.len()).map_err(|_| failed_to_encode())?,
                name,
            )),
            None => None,
        };
        let cipher = secret.map_or(std::ptr::null(), |(cipher, ..)| cipher);
        let (pass, pass_len) = secret.map_or((&[][..], 0), |(_, pass, len, _)| (pass, len));
        let none: *mut std::ffi::c_void = std::ptr::null_mut();
        let is_own = matches!(self.kind, KeyType::RsaPss | KeyType::Dh);
        // SAFETY: live objects; the passphrase goes with its length, and its pointer is not null, so that no function
        // asks for one.
        let done = unsafe {
            match (format, is_pem) {
                (Encoding::Pkcs1, true) => c::PEM_write_bio_RSAPrivateKey(
                    bio.ptr(),
                    self.rsa().ok_or_else(failed_to_encode)?,
                    cipher,
                    pass.as_ptr().cast_mut(),
                    pass_len,
                    None,
                    none,
                ),
                (Encoding::Pkcs1, false) => {
                    return self.rsa_private().ok_or_else(failed_to_encode);
                }
                (Encoding::Sec1, true) => c::PEM_write_bio_ECPrivateKey(
                    bio.ptr(),
                    self.ec().ok_or_else(failed_to_encode)?,
                    cipher,
                    pass.as_ptr().cast_mut(),
                    pass_len,
                    None,
                    none,
                ),
                (Encoding::Sec1, false) => {
                    let ec = self.ec().ok_or_else(failed_to_encode)?;
                    return der(|out| c::i2d_ECPrivateKey(ec, out))
                        .map(Wiped::from)
                        .ok_or_else(failed_to_encode);
                }
                _ if is_own || cipher.is_null() => {
                    let der = self.pkcs8()?;
                    let (name, der) = match secret {
                        Some((.., name)) => (
                            c"ENCRYPTED PRIVATE KEY",
                            Wiped::from(pbes2(&der, name, pass).ok_or_else(failed_to_encode)?),
                        ),
                        None => (c"PRIVATE KEY", der),
                    };
                    return match is_pem {
                        true => pem(name, &der)
                            .map(Wiped::from)
                            .ok_or_else(failed_to_encode),
                        false => Ok(der),
                    };
                }
                (_, true) => c::PEM_write_bio_PKCS8PrivateKey(
                    bio.ptr(),
                    self.ptr(),
                    cipher,
                    pass.as_ptr().cast(),
                    pass_len,
                    None,
                    none,
                ),
                (_, false) => c::i2d_PKCS8PrivateKey_bio(
                    bio.ptr(),
                    self.ptr(),
                    cipher,
                    pass.as_ptr().cast(),
                    pass_len,
                    None,
                    none,
                ),
            }
        };
        match done {
            1 => Ok(bio.bytes().into()),
            _ => Err(failed_to_encode()),
        }
    }
}

impl Clone for Evp {
    fn clone(&self) -> Evp {
        // SAFETY: a live key; the new reference is the new value's.
        unsafe { c::EVP_PKEY_up_ref(self.ptr()) };
        Evp(self.0)
    }
}

impl ReadError {
    /// The error queue as an error.
    fn failed() -> ReadError {
        ReadError::Failed(Box::new(OsslError::peeked("")))
    }
}

fn failed_to_encode() -> OsslError {
    OsslError::first("Failed to encode key")
}

/// The point as bytes.
///
/// # Safety
/// `group` and `point` are live and belong together, or null.
pub(crate) unsafe fn point_bytes(
    group: *const c::EC_GROUP,
    point: *const c::EC_POINT,
    is_compressed: bool,
) -> Option<Vec<u8>> {
    if group.is_null() || point.is_null() {
        return None;
    }
    let form = match is_compressed {
        true => c::point_conversion_form_t::POINT_CONVERSION_COMPRESSED,
        false => c::point_conversion_form_t::POINT_CONVERSION_UNCOMPRESSED,
    };
    let none = std::ptr::null_mut();
    // SAFETY: with no buffer the function gives the length; then it writes that many bytes.
    unsafe {
        let len = c::EC_POINT_point2oct(group, point, form, std::ptr::null_mut(), 0, none);
        let mut out = vec![0u8; len];
        let wrote = c::EC_POINT_point2oct(group, point, form, out.as_mut_ptr(), len, none);
        (len != 0 && wrote == len).then_some(out)
    }
}

/// The bytes of the first PEM block with the name `name`. Errors stay in the queue.
pub(crate) fn pem_block(
    input: &[u8],
    name: &std::ffi::CStr,
    pass: &Passphrase<'_>,
) -> Option<Wiped> {
    let bio = Bio::of_bytes(input)?;
    let mut data: *mut u8 = std::ptr::null_mut();
    let mut len = 0;
    // SAFETY: live objects; the function gives a new buffer of `len` bytes, which we free.
    unsafe {
        let done = c::PEM_bytes_read_bio(
            &raw mut data,
            &raw mut len,
            std::ptr::null_mut(),
            name.as_ptr(),
            bio.ptr(),
            Some(give_passphrase),
            pass.ptr(),
        );
        if done != 1 {
            return None;
        }
        let out = slice(data, usize::try_from(len).unwrap_or(0)).into();
        c::OPENSSL_free(data.cast());
        Some(out)
    }
}

/// A PEM text with no headers.
pub(crate) fn pem(name: &std::ffi::CStr, der: &[u8]) -> Option<Vec<u8>> {
    let bio = Bio::empty()?;
    let len = long(der.len())?;
    // SAFETY: live objects; the slice goes with its length.
    let done =
        unsafe { c::PEM_write_bio(bio.ptr(), name.as_ptr(), c"".as_ptr(), der.as_ptr(), len) };
    (done > 0).then(|| bio.bytes())
}

/// Whether the DER value is a PKCS8 key with a passphrase (node: `IsEncryptedPrivateKeyInfo`): a sequence whose first
/// value is no number.
fn is_encrypted_pkcs8(der: &[u8]) -> bool {
    match own::Reader(der).enter(own::SEQUENCE) {
        Some(inner) => inner.0.first().is_some_and(|tag| *tag != own::INTEGER),
        None => false,
    }
}

/// The PKCS8 bytes of a private key, without its passphrase.
fn pkcs8_of(input: &[u8], is_pem: bool, pass: &Passphrase<'_>) -> Option<Wiped> {
    if is_pem && let Some(der) = pem_block(input, c"PRIVATE KEY", pass) {
        return Some(der);
    }
    let from_pem;
    let der: &[u8] = match is_pem {
        true => {
            from_pem = pem_block(input, c"ENCRYPTED PRIVATE KEY", pass)?;
            &from_pem
        }
        false if is_encrypted_pkcs8(input) => input,
        false => return Some(input.into()),
    };
    open_pbes2(der, pass.0?)
}

/// The object identifier of a cipher; empty if it has none.
fn cipher_oid(cipher: Cipher) -> &'static [u8] {
    // SAFETY: a table of the library.
    unsafe {
        let object = c::OBJ_nid2obj(cipher.nid());
        slice(c::OBJ_get0_data(object), c::OBJ_length(object))
    }
}

/// The PKCS8 bytes in a key that PBES2 encrypts (RFC 8018, A.4). The library decrypts only keys that it reads itself.
fn open_pbes2(der: &[u8], pass: &[u8]) -> Option<Wiped> {
    use own::{OCTETS, OID, SEQUENCE};
    let mut info = own::Reader(der).enter(SEQUENCE)?;
    let mut id = info.enter(SEQUENCE)?;
    let sealed = info.take(OCTETS)?;
    id.take(OID).filter(|oid| *oid == own::PBES2)?;
    let mut both = id.enter(SEQUENCE)?;
    let (mut kdf, mut with) = (both.enter(SEQUENCE)?, both.enter(SEQUENCE)?);
    kdf.take(OID).filter(|oid| *oid == own::PBKDF2)?;
    let mut params = kdf.enter(SEQUENCE)?;
    let salt = params.take(OCTETS)?;
    // (the most rounds that the library takes: the file says the number)
    let rounds = params.small().filter(|n| (1..=100_000_000).contains(n))?;
    // (the length of the key, which can be there, is the one of the cipher)
    params.number();
    let alg = match params.enter(SEQUENCE) {
        None => Alg::Sha1,
        Some(mut hash) => match hash.take(OID)?.strip_prefix(own::HMAC)? {
            [7] => Alg::Sha1,
            [8] => Alg::Sha224,
            [9] => Alg::Sha256,
            [10] => Alg::Sha384,
            [11] => Alg::Sha512,
            _ => return None,
        },
    };
    let (oid, iv) = (with.take(OID)?, with.take(OCTETS)?);
    let (name, cipher) = super::cipher::names()
        .filter_map(|name| Some((name, Cipher::of_name(name)?)))
        .find(|(_, cipher)| !cipher.is_aead() && cipher_oid(*cipher) == oid)?;
    let mut key = Wiped::new(cipher.key_len());
    if !crate::kdf::pbkdf2(alg, pass, salt, rounds, &mut key) {
        return None;
    }
    let mut work = super::cipher::Crypter::new(cipher, false, &key, Some(iv), None, name).ok()?;
    let mut out = Wiped::new(work.room(sealed.len()));
    let len = work.update(sealed, &mut out).ok()?;
    let end = Wiped::from(work.end().ok()?);
    let text = out.get(..len)?;
    let mut plain = Wiped::new(text.len() + end.len());
    plain.get_mut(..text.len())?.copy_from_slice(text);
    plain.get_mut(text.len()..)?.copy_from_slice(&end);
    Some(plain)
}

/// Encrypts PKCS8 bytes as PBES2 does (RFC 8018), with PBKDF2 and HMAC-SHA256.
fn pbes2(der: &[u8], name: &str, pass: &[u8]) -> Option<Vec<u8>> {
    let cipher = Cipher::of_name(name)?;
    let id = cipher_oid(cipher);
    if id.is_empty() || cipher.iv_len() == 0 || cipher.is_aead() {
        return None;
    }
    let mut salt = [0u8; 16];
    let mut iv = vec![0u8; cipher.iv_len()];
    // SAFETY: the slices go with their lengths.
    let rand_ok = unsafe {
        c::RAND_bytes(salt.as_mut_ptr(), salt.len()) == 1
            && c::RAND_bytes(iv.as_mut_ptr(), iv.len()) == 1
    };
    if !rand_ok {
        return None;
    }
    let rounds: u32 = 2048;
    let mut key = Wiped::new(cipher.key_len());
    if !crate::kdf::pbkdf2(Alg::Sha256, pass, &salt, rounds, &mut key) {
        return None;
    }
    let mut work = super::cipher::Crypter::new(cipher, true, &key, Some(&iv), None, name).ok()?;
    let mut out = vec![0u8; work.room(der.len())];
    let len = work.update(der, &mut out).ok()?;
    out.truncate(len);
    out.extend(work.end().ok()?);
    use own::{NULL, OCTETS, OID, SEQUENCE, value};
    let hash = value(SEQUENCE, &[&value(OID, &[own::HMAC_SHA256]), &[NULL, 0]]);
    let params = [
        &value(OCTETS, &[&salt])[..],
        &own::number(&rounds.to_be_bytes()),
        &hash,
    ]
    .concat();
    let kdf = [value(OID, &[own::PBKDF2]), value(SEQUENCE, &[&params])].concat();
    let with = [value(OID, &[id]), value(OCTETS, &[&iv])].concat();
    let both = [value(SEQUENCE, &[&kdf]), value(SEQUENCE, &[&with])].concat();
    let id = [value(OID, &[own::PBES2]), value(SEQUENCE, &[&both])].concat();
    Some(value(
        SEQUENCE,
        &[&value(SEQUENCE, &[&id]), &value(OCTETS, &[&out])],
    ))
}

/// The object identifier of a hash function.
fn hash_oid(alg: Alg) -> Option<&'static [u8]> {
    // SAFETY: tables of the library.
    unsafe {
        let md = alg.evp();
        if md.is_null() {
            return None;
        }
        let object = c::OBJ_nid2obj(c::EVP_MD_type(md));
        Some(slice(c::OBJ_get0_data(object), c::OBJ_length(object)))
    }
}

/// The AlgorithmIdentifier of an RSA-PSS key (RFC 4055, 3.1). A value that is the default is not written.
fn pss_id(pss: Option<Pss>) -> Vec<u8> {
    use own::{NULL, OID, SEQUENCE, value};
    let hash = |alg: Alg| {
        let oid = value(OID, &[hash_oid(alg).unwrap_or_default()]);
        value(SEQUENCE, &[&oid, &[NULL, 0]])
    };
    let params = pss.map(|pss| {
        let mut out = Vec::new();
        if pss.hash != Alg::Sha1 {
            out.extend(value(0xa0, &[&hash(pss.hash)]));
        }
        if pss.mgf1 != Alg::Sha1 {
            let mgf = value(SEQUENCE, &[&value(OID, &[own::MGF1]), &hash(pss.mgf1)]);
            out.extend(value(0xa1, &[&mgf]));
        }
        if pss.salt != 20 {
            out.extend(value(0xa2, &[&own::number(&pss.salt.to_be_bytes())]));
        }
        value(SEQUENCE, &[&out])
    });
    let oid = value(OID, &[own::RSA_PSS]);
    value(SEQUENCE, &[&oid, params.as_deref().unwrap_or_default()])
}

/// A private DH key in PKCS8 bytes (PKCS #3): the prime, the generator, the number.
fn dh_of_pkcs8(der: &[u8]) -> Option<Pkey> {
    let mut info = own::Reader(der).enter(own::SEQUENCE)?;
    info.number()?;
    let mut id = info.enter(own::SEQUENCE)?;
    id.take(own::OID).filter(|oid| *oid == own::DH)?;
    let mut params = id.enter(own::SEQUENCE)?;
    let (p, g) = (params.number()?, params.number()?);
    let x = info.enter(own::OCTETS)?.number()?;
    let key = super::dh::Group::new(p, g)?.with_private(x)?;
    err::clear();
    Some(key)
}

/// The name of a curve, or of a hash function, as a number of OpenSSL.
pub(crate) fn nid_of_name(name: &str) -> Option<i32> {
    let name = CString::new(name).ok()?;
    // SAFETY: a text with a zero at its end.
    unsafe {
        match c::EC_curve_nist2nid(name.as_ptr()) {
            0 => match c::OBJ_sn2nid(name.as_ptr()) {
                0 => None,
                nid => Some(nid),
            },
            nid => Some(nid),
        }
    }
}
