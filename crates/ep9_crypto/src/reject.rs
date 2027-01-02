// Ported for ep9 from OpenSSL crypto/rsa/rsa_pk1.c and crypto/rsa/rsa_ossl.c (openssl-3.6.3).
// Copyright 1995-2023 The OpenSSL Project Authors. All Rights Reserved. Apache License 2.0, see THIRD-PARTY-LICENSE.

//! The padding of an RSA decryption with PKCS #1 v1.5 (RFC 8017, 7.2.2) without an answer about it: OpenSSL's implicit
//! rejection (draft-irtf-cfrg-rsa-guidance). Bytes with a wrong padding give a message that the key and the input make,
//! the same one each time. So nobody can learn from errors, or from the time, which inputs have a right padding
//! (Bleichenbacher's attack). The messages are those of OpenSSL, byte for byte: 2 programs that share a key tell nothing
//! either.

use crate::digest::{Alg, Sum};
use crate::mac::hmac;
use crate::wiped::{Wiped, wipe};
use std::hint::black_box;

/// Zero and the kind 2 in front of the padding, and the least padding.
const HEAD: u32 = 2 + 8;
/// How many lengths are drawn for a made message.
const DRAWS: usize = 128;

/// All bits if `a` is less than `b`, which both are below 2^31; else none.
fn less(a: u32, b: u32) -> u32 {
    black_box((a.wrapping_sub(b) >> 31).wrapping_neg())
}

fn equal(a: u32, b: u32) -> u32 {
    less(a ^ b, 1)
}

/// `a` if `mask` has all bits, `b` if it has none.
fn pick(mask: u32, a: u32, b: u32) -> u32 {
    (mask & a) | (!mask & b)
}

/// `len` bytes that only the key and the input make.
fn made(seed: &[u8], label: &[u8], len: usize) -> Option<Wiped> {
    let bits = u16::try_from(len * 8).ok()?.to_be_bytes();
    let mut out = Wiped::new(len);
    for (i, to) in (0u16..).zip(out.chunks_mut(32)) {
        let sum = hmac(Alg::Sha256, seed, &[&i.to_be_bytes(), label, &bits])?;
        to.copy_from_slice(sum.get(..to.len())?);
    }
    Some(out)
}

/// The message in `block`, which is as long as the key. `exponent`: the private one, `sent`: the input; both have the
/// length of the block too. `None`: the lengths are not right.
pub(crate) fn open(block: &[u8], exponent: &[u8], sent: &[u8]) -> Option<Wiped> {
    let size = u32::try_from(block.len()).ok()?;
    let most = size.checked_sub(HEAD).filter(|most| *most > 0)?;
    if exponent.len() != block.len() || sent.len() != block.len() {
        return None;
    }
    let mut sum = Sum::new(Alg::Sha256);
    sum.update(exponent);
    let (mut hash, used) = sum.close();
    sum.wipe();
    let seed = hash.get(..used).and_then(|h| hmac(Alg::Sha256, h, &[sent]));
    wipe(&mut hash);
    let seed = seed?;
    let message = made(&seed, b"message", block.len())?;
    // The last draw that fits is the length.
    let mask = u32::MAX >> most.leading_zeros();
    let draws = made(&seed, b"length", DRAWS * 2)?;
    let len = draws.as_chunks::<2>().0.iter().fold(0, |len, draw| {
        let draw = u32::from(u16::from_be_bytes(*draw)) & mask;
        pick(less(draw, most), draw, len)
    });

    // The first zero behind the kind. (0: there is none)
    let (mut zero, mut is_found) = (0, 0);
    for (i, b) in (0u32..).zip(block).skip(2) {
        let is_zero = equal(u32::from(*b), 0);
        zero = pick(!is_found & is_zero, i, zero);
        is_found |= is_zero;
    }
    let (first, kind) = (u32::from(*block.first()?), u32::from(*block.get(1)?));
    let is_good = equal(first, 0) & equal(kind, 2) & !less(zero, HEAD);

    let at = pick(is_good, zero + 1, size - len) as usize;
    let (real, message) = (block.get(at..)?, message.get(at..)?);
    let mut out = Wiped::new(real.len());
    for (to, (a, b)) in out.iter_mut().zip(real.iter().zip(message)) {
        *to = pick(is_good, u32::from(*a), u32::from(*b)) as u8;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_padding_gives_a_made_message() {
        let (key, sent) = ([5; 128], [9; 128]);
        let open = |block: &[u8]| open(block, &key, &sent).unwrap();
        let mut block = [7; 128];
        block[..2].copy_from_slice(&[0, 2]);
        let made = open(&block);
        assert!(made.len() < 118 && !made.iter().all(|b| *b == 7));
        // (the padding has 7 bytes; another kind; another first byte)
        for (at, value) in [(9, 0), (1, 1), (0, 1)] {
            let mut block = block;
            block[60] = 0;
            block[at] = value;
            assert_eq!(made, open(&block), "{at}");
        }
        for at in [10, 11, 60, 126, 127] {
            let mut block = block;
            block[at] = 0;
            assert_eq!(*open(&block), block[at + 1..], "{at}");
        }
        assert_ne!(made, super::open(&block, &key, &[8; 128]).unwrap());
        assert_ne!(made, super::open(&block, &[4; 128], &sent).unwrap());
        assert!(super::open(&block, &key[1..], &sent).is_none());
        assert!(super::open(&block[..10], &key[..10], &sent[..10]).is_none());
    }
}
