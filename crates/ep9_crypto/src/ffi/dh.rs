// Ported for ep9 from Node.js deps/ncrypto/ncrypto.cc (v24.22.1).

//! Diffie-Hellman over a prime: a port of `DHPointer` of node's ncrypto.

use std::ffi::c_int;

use super::bn::{self, Bn};
use super::pkey::{Dh, Pkey};
use super::{Bio, Passphrase, c, err, give_passphrase};
use crate::key::KeyType;
use crate::wiped::Wiped;

/// Why the key of the other side is not taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PeerProblem {
    Failed,
    TooSmall,
    TooLarge,
    Invalid,
}

/// The parameters of a group, and a key pair in it or not.
pub struct Group {
    dh: Dh,
    /// One of the groups with a name: node checks it no more.
    is_named: bool,
}

// SAFETY: the object belongs to this value alone, and a `&Group` only reads it (aws-lc locks what it makes later).
unsafe impl Send for Group {}

/// The last parts of the primes of RFC 2409 that aws-lc does not have: between the same first bits of pi and 64 ones.
const PI: &[u8] =
    b"C90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3\
CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A63";
const MODP1: &[u8] = b"A3620";
const MODP2: &[u8] = b"7ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381";

/// The bytes of a prime: 64 ones, hex digits, 64 ones.
fn old_prime(end: &[u8]) -> Vec<u8> {
    let digit = |d: &u8| (*d as char).to_digit(16).unwrap_or(0) as u8;
    let digits: Vec<u8> = PI.iter().chain(end).map(digit).collect();
    let mut out = vec![0xff; 8];
    out.extend(digits.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b));
    out.extend([0xff; 8]);
    out
}

/// The prime of a group with a name, and the bits of a private key that are as strong as it (OpenSSL's table).
fn prime_of(name: &str) -> Option<(Bn, u32)> {
    type Get = unsafe extern "C" fn(*mut c::BIGNUM) -> *mut c::BIGNUM;
    let (get, bits): (Get, u32) = match name {
        "modp1" => return Some((Bn::from_bytes(&old_prime(MODP1))?, 0)),
        "modp2" => return Some((Bn::from_bytes(&old_prime(MODP2))?, 0)),
        "modp5" => (c::BN_get_rfc3526_prime_1536, 200),
        "modp14" => (c::BN_get_rfc3526_prime_2048, 225),
        "modp15" => (c::BN_get_rfc3526_prime_3072, 275),
        "modp16" => (c::BN_get_rfc3526_prime_4096, 325),
        "modp17" => (c::BN_get_rfc3526_prime_6144, 375),
        "modp18" => (c::BN_get_rfc3526_prime_8192, 400),
        _ => return None,
    };
    // SAFETY: with null the function makes a new number, which is ours.
    Some((unsafe { Bn::of(get(std::ptr::null_mut())) }?, bits))
}

impl Group {
    fn of(p: Bn, g: Bn) -> Option<Group> {
        // SAFETY: live objects; the DH owns the numbers when the function gives 1.
        unsafe {
            let dh = Dh::of(c::DH_new())?;
            if c::DH_set0_pqg(dh.ptr(), p.ptr(), std::ptr::null_mut(), g.ptr()) != 1 {
                return None;
            }
            p.release();
            g.release();
            Some(Group {
                dh,
                is_named: false,
            })
        }
    }

    /// A group of big-endian numbers.
    pub fn new(prime: &[u8], generator: &[u8]) -> Option<Group> {
        Group::of(Bn::from_bytes(prime)?, Bn::from_bytes(generator)?)
    }

    /// A group of RFC 2409 or RFC 3526, by its name in small letters.
    pub fn named(name: &str) -> Option<Group> {
        let (prime, bits) = prime_of(&name.to_ascii_lowercase())?;
        let group = Group::of(prime, Bn::from_word(2)?)?;
        if bits != 0 {
            // SAFETY: a live object.
            unsafe { c::DH_set_length(group.dh.ptr(), bits as _) };
        }
        Some(Group {
            is_named: true,
            ..group
        })
    }

    /// A new group with a safe prime of `bits` bits.
    pub fn generate(bits: u32, generator: u32) -> Option<Group> {
        err::clear();
        // SAFETY: a live object, which is ours.
        unsafe {
            let dh = Dh::of(c::DH_new())?;
            let done = c::DH_generate_parameters_ex(
                dh.ptr(),
                c_int::try_from(bits).ok()?,
                c_int::try_from(generator).ok()?,
                std::ptr::null_mut(),
            );
            err::clear();
            (done == 1).then_some(Group {
                dh,
                is_named: false,
            })
        }
    }

    /// node: `verifyError`, the bits of OpenSSL's `DH_check`. `None`: the check failed.
    pub fn check(&self) -> Option<i32> {
        if self.is_named {
            return Some(0);
        }
        let mut codes = 0;
        // SAFETY: a live object.
        let done = unsafe { c::DH_check(self.dh.ptr(), &raw mut codes) };
        err::clear();
        (done == 1).then_some(codes)
    }

    /// A number of the object.
    ///
    /// # Safety
    /// `get` is one of the `DH_get0_*` functions.
    unsafe fn number(
        &self,
        get: unsafe extern "C" fn(*const c::DH) -> *const c::BIGNUM,
    ) -> Option<Wiped> {
        // SAFETY: a live object and its number, which is copied.
        unsafe { bn::bytes(get(self.dh.ptr()), 0) }
    }

    pub fn prime(&self) -> Option<Wiped> {
        // SAFETY: a `DH_get0` function.
        unsafe { self.number(c::DH_get0_p) }
    }

    pub fn generator(&self) -> Option<Wiped> {
        // SAFETY: a `DH_get0` function.
        unsafe { self.number(c::DH_get0_g) }
    }

    pub fn public_key(&self) -> Option<Wiped> {
        // SAFETY: a `DH_get0` function.
        unsafe { self.number(c::DH_get0_pub_key) }
    }

    pub fn private_key(&self) -> Option<Wiped> {
        // SAFETY: a `DH_get0` function.
        unsafe { self.number(c::DH_get0_priv_key) }
    }

    /// A key pair: a new private key if there is none, and its public key.
    pub fn generate_keys(&mut self) -> Option<Wiped> {
        // SAFETY: a live object.
        let done = unsafe { c::DH_generate_key(self.dh.ptr()) };
        err::clear();
        (done == 1).then(|| self.public_key())?
    }

    pub fn set_public_key(&mut self, bytes: &[u8]) -> bool {
        self.set_key(bytes, true)
    }

    pub fn set_private_key(&mut self, bytes: &[u8]) -> bool {
        self.set_key(bytes, false)
    }

    fn set_key(&mut self, bytes: &[u8], is_public: bool) -> bool {
        let Some(n) = Bn::from_bytes(bytes) else {
            return false;
        };
        let none = std::ptr::null_mut();
        let (public, private) = match is_public {
            true => (n.ptr(), none),
            false => (none, n.ptr()),
        };
        // SAFETY: live objects; the DH owns the number when the function gives 1, and null changes nothing.
        let done = unsafe { c::DH_set0_key(self.dh.ptr(), public, private) } == 1;
        if done {
            n.release();
        }
        done
    }

    /// Whether the key of the other side can be used in this group.
    pub fn check_peer(&self, key: &[u8]) -> Result<(), PeerProblem> {
        let Some(n) = Bn::from_bytes(key) else {
            return Err(PeerProblem::Failed);
        };
        let mut codes = 0;
        // SAFETY: live objects.
        let done = unsafe { c::DH_check_pub_key(self.dh.ptr(), n.ptr(), &raw mut codes) };
        err::clear();
        match codes {
            _ if done != 1 => Err(PeerProblem::Failed),
            0 => Ok(()),
            _ if codes & c::DH_CHECK_PUBKEY_TOO_SMALL != 0 => Err(PeerProblem::TooSmall),
            _ if codes & c::DH_CHECK_PUBKEY_TOO_LARGE != 0 => Err(PeerProblem::TooLarge),
            _ => Err(PeerProblem::Invalid),
        }
    }

    /// The secret that both sides have, with the size of the prime.
    pub fn secret(&self, peer: &[u8]) -> Option<Wiped> {
        let n = Bn::from_bytes(peer)?;
        // SAFETY: live objects; the function writes `DH_size` bytes.
        unsafe {
            let size = usize::try_from(c::DH_size(self.dh.ptr())).ok()?;
            let mut out = Wiped::new(size);
            let wrote = c::DH_compute_key_padded(out.as_mut_ptr(), n.ptr(), self.dh.ptr());
            err::clear();
            (usize::try_from(wrote) == Ok(size)).then_some(out)
        }
    }

    /// The pair as a key. It must have a public key.
    pub(crate) fn into_pkey(self) -> Option<Pkey> {
        Pkey::of_dh(self.dh)
    }

    /// The private key with the number `x`, and its public key.
    pub(crate) fn with_private(mut self, x: &[u8]) -> Option<Pkey> {
        // (`DH_generate_key` keeps a private key that is there, and makes the public key)
        self.set_private_key(x).then_some(())?;
        self.generate_keys()?;
        self.into_pkey()
    }
}

/// The groups with a name.
pub const NAMES: [&str; 8] = [
    "modp1", "modp2", "modp5", "modp14", "modp15", "modp16", "modp17", "modp18",
];

const _: () = assert!(c::EVP_PKEY_DH == 28, "the number of KeyType::Dh");
const _: KeyType = KeyType::Dh;

/// The size of the prime of `text`, a PEM block of DH parameters. `None`: it has no such block.
pub fn bits_of_pem(text: &[u8]) -> Option<u32> {
    err::clear();
    let bio = Bio::of_bytes(text)?;
    let pass = Passphrase(None);
    let none = std::ptr::null_mut();
    // SAFETY: live objects; the result is ours.
    let bits = unsafe {
        let give = Some(give_passphrase as _);
        Dh::of(c::PEM_read_bio_DHparams(bio.ptr(), none, give, pass.ptr()))
            .map(|dh| c::DH_bits(dh.ptr()))
    };
    err::clear();
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_agree_on_a_secret() {
        for name in NAMES {
            let (Some(mut a), Some(mut b)) = (Group::named(name), Group::named(name)) else {
                unreachable!("no group {name}");
            };
            let (to_b, to_a) = (a.generate_keys().unwrap(), b.generate_keys().unwrap());
            assert_eq!(a.check_peer(&to_a), Ok(()), "{name}");
            let secret = a.secret(&to_a).unwrap();
            assert_eq!(secret, b.secret(&to_b).unwrap(), "{name}");
            assert_eq!(secret.len(), a.prime().unwrap().len(), "{name}");
        }
    }

    /// The 2 primes that are written here are safe primes.
    #[test]
    fn old_primes_are_safe() {
        for (end, size) in [(MODP1, 96), (MODP2, 128)] {
            let p = old_prime(end);
            assert_eq!(p.len(), size);
            let group = Group::new(&p, &[2]).unwrap();
            let bad = c::DH_CHECK_P_NOT_PRIME | c::DH_CHECK_P_NOT_SAFE_PRIME;
            assert_eq!(group.check().unwrap() & bad, 0);
        }
    }
}
