// Ported for ep9 from Node.js src/crypto/crypto_ec.cc (v24.22.1).

//! Elliptic curves: the class `ECDH`, and a secret of 2 keys.

use super::bn::Bn;
use super::pkey::{EcKey, EcPoint, Pkey, point_bytes};
use super::{c, err};
use crate::key::Curve;
use crate::wiped::Wiped;

/// The pair of an `ECDH` object: each half may be missing.
pub struct Ecdh {
    key: EcKey,
    /// The pair was checked, and nothing changed since.
    is_checked: bool,
}

// SAFETY: the object belongs to this value alone.
unsafe impl Send for Ecdh {}

/// Why a private key is not taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrivateProblem {
    /// It is 0, or not below the order of the curve.
    NotValid,
    Failed,
}

/// The result of [`Ecdh::secret`] when there is none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SecretProblem {
    /// The own pair has no private key, or its halves do not belong together.
    Pair,
    /// The bytes of the other side are no point of the curve.
    Peer,
    Failed,
}

/// A point of the curve, or `None`.
///
/// # Safety
/// `group` is live.
unsafe fn point(group: *const c::EC_GROUP, bytes: &[u8]) -> Option<EcPoint> {
    let none = std::ptr::null_mut();
    // SAFETY: the rule of this function; the slice goes with its length; the result is ours.
    unsafe {
        let p = EcPoint::of(c::EC_POINT_new(group))?;
        let done = c::EC_POINT_oct2point(group, p.ptr(), bytes.as_ptr(), bytes.len(), none);
        err::clear();
        (done == 1).then_some(p)
    }
}

impl Ecdh {
    pub fn new(curve: Curve) -> Option<Ecdh> {
        // SAFETY: the result is ours.
        let key = unsafe { EcKey::of(c::EC_KEY_new_by_curve_name(curve.nid())) }?;
        Some(Ecdh {
            key,
            is_checked: false,
        })
    }

    fn group(&self) -> *const c::EC_GROUP {
        // SAFETY: a live key.
        unsafe { c::EC_KEY_get0_group(self.key.ptr()) }
    }

    pub fn generate(&mut self) -> bool {
        // SAFETY: a live key.
        let done = unsafe { c::EC_KEY_generate_key(self.key.ptr()) } == 1;
        err::clear();
        self.is_checked = done;
        done
    }

    /// `form`: 2 compressed, 4 uncompressed, 6 hybrid.
    pub fn public_key(&self, form: u32) -> Option<Vec<u8>> {
        // SAFETY: a live key, its group and its point.
        let bytes = unsafe {
            point_bytes(
                self.group(),
                c::EC_KEY_get0_public_key(self.key.ptr()),
                form == 2,
            )
        };
        bytes.map(|bytes| hybrid(bytes, form))
    }

    /// (With no zeros in front, as in node.)
    pub fn private_key(&self) -> Option<Wiped> {
        // SAFETY: a live key and its number.
        unsafe { super::bn::bytes(c::EC_KEY_get0_private_key(self.key.ptr()), 0) }
    }

    pub fn set_private(&mut self, bytes: &[u8]) -> Result<(), PrivateProblem> {
        let n = Bn::from_bytes(bytes).ok_or(PrivateProblem::Failed)?;
        let none = std::ptr::null_mut();
        let group = self.group();
        // SAFETY: live objects; the functions copy what they take.
        unsafe {
            if c::BN_is_zero(n.ptr()) == 1 || c::BN_cmp(n.ptr(), c::EC_GROUP_get0_order(group)) >= 0
            {
                return Err(PrivateProblem::NotValid);
            }
            let p = EcPoint::of(c::EC_POINT_new(group)).ok_or(PrivateProblem::Failed)?;
            let null = std::ptr::null();
            let done = c::EC_POINT_mul(group, p.ptr(), n.ptr(), null, null.cast(), none) == 1
                && c::EC_KEY_set_private_key(self.key.ptr(), n.ptr()) == 1
                && c::EC_KEY_set_public_key(self.key.ptr(), p.ptr()) == 1;
            err::clear();
            self.is_checked = false;
            done.then_some(()).ok_or(PrivateProblem::Failed)
        }
    }

    pub fn set_public(&mut self, bytes: &[u8]) -> bool {
        // SAFETY: live objects; the key copies the point.
        let done = unsafe {
            point(self.group(), bytes)
                .is_some_and(|p| c::EC_KEY_set_public_key(self.key.ptr(), p.ptr()) == 1)
        };
        self.is_checked = false;
        err::clear();
        done
    }

    fn is_pair(&mut self) -> bool {
        // SAFETY: a live key.
        unsafe {
            self.is_checked = self.is_checked
                || !c::EC_KEY_get0_private_key(self.key.ptr()).is_null()
                    && c::EC_KEY_check_key(self.key.ptr()) == 1;
        }
        err::clear();
        self.is_checked
    }

    pub fn secret(&mut self, peer: &[u8]) -> Result<Wiped, SecretProblem> {
        if !self.is_pair() {
            return Err(SecretProblem::Pair);
        }
        // SAFETY: live objects; the function writes at most the bytes of a coordinate.
        unsafe {
            let p = point(self.group(), peer).ok_or(SecretProblem::Peer)?;
            let size = (c::EC_GROUP_get_degree(self.group()) as usize).div_ceil(8);
            let mut out = Wiped::new(size);
            let wrote =
                c::ECDH_compute_key(out.as_mut_ptr().cast(), size, p.ptr(), self.key.ptr(), None);
            err::clear();
            match usize::try_from(wrote) == Ok(size) {
                true => Ok(out),
                false => Err(SecretProblem::Failed),
            }
        }
    }

    pub(crate) fn to_pkey(&self) -> Option<Pkey> {
        Pkey::of_ec(&self.key)
    }
}

/// An uncompressed point in the hybrid form, which aws-lc does not write: the first byte also has the sign of y.
fn hybrid(mut bytes: Vec<u8>, form: u32) -> Vec<u8> {
    let is_odd = bytes.last().is_some_and(|b| b & 1 == 1);
    if form == 6
        && let Some(first) = bytes.first_mut()
    {
        *first = 6 + u8::from(is_odd);
    }
    bytes
}

/// `ECDH.convertKey`: the bytes of a point in another form.
pub fn convert(curve: Curve, bytes: &[u8], form: u32) -> Option<Vec<u8>> {
    let pair = Ecdh::new(curve)?;
    // SAFETY: a live group and a point of it.
    let out = unsafe {
        let p = point(pair.group(), bytes)?;
        point_bytes(pair.group(), p.ptr(), form == 2)?
    };
    Some(hybrid(out, form))
}
