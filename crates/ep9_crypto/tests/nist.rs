//! The examples of the NIST standards and of the RFCs, `data/nist.txt`, through this crate's own functions.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use ep9_crypto::cipher::{Cipher, Crypter, Mode};
use ep9_crypto::digest::{Alg, Sum};
use ep9_crypto::key::{Curve, KeyData, KeyType};
use ep9_crypto::sign::{self, How};
use ep9_crypto::{ec::Ecdh, kdf, mac};

fn bytes(hex: &str) -> Vec<u8> {
    if hex == "-" {
        return Vec::new();
    }
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).unwrap() as u8).collect();
    assert_eq!(digits.len() % 2, 0);
    digits.chunks(2).map(|c| c[0] << 4 | c[1]).collect()
}

fn alg(name: &str) -> Alg {
    Alg::of_name(name.as_bytes()).unwrap()
}

/// The whole work of a cipher, the input in parts of `part` bytes.
fn run(mut work: Crypter, data: &[u8], part: usize) -> (Vec<u8>, Crypter) {
    let mut out = Vec::new();
    for data in data.chunks(part) {
        let mut room = vec![0u8; work.room(data.len())];
        let len = work.update(data, &mut room).unwrap();
        out.extend(&room[..len]);
    }
    out.extend(work.end().unwrap());
    (out, work)
}

fn start(name: &str, encrypts: bool, key: &str, iv: &str, tag_len: Option<usize>) -> Crypter {
    let cipher = Cipher::of_name(name).unwrap();
    let iv = bytes(iv);
    let iv = (cipher.iv_len() != 0).then_some(&iv[..]);
    Crypter::new(cipher, encrypts, &bytes(key), iv, tag_len, name).unwrap()
}

#[test]
fn the_examples_of_the_standards() {
    let mut count = 0;
    for line in include_str!("data/nist.txt").lines() {
        if line.starts_with('#') {
            continue;
        }
        count += 1;
        let parts: Vec<&str> = line.split(' ').collect();
        let want = bytes(parts.last().unwrap());
        let n = |text: &str| text.parse::<u32>().unwrap();
        let mut out = vec![0u8; want.len()];
        match parts[..] {
            ["digest", name, text, _] => {
                let mut sum = Sum::new(alg(name));
                sum.update(&bytes(text));
                sum.finish_into(&mut out);
            }
            ["hmac", name, key, text, _] => {
                out = mac::hmac(alg(name), &bytes(key), &[&bytes(text)])
                    .unwrap()
                    .to_vec();
            }
            ["pbkdf2", name, password, salt, rounds, _] => {
                let (password, salt) = (bytes(password), bytes(salt));
                assert!(kdf::pbkdf2(
                    alg(name),
                    &password,
                    &salt,
                    n(rounds),
                    &mut out
                ));
            }
            ["scrypt", password, salt, cost, r, p, _] => {
                let costs = (n(cost).into(), n(r), n(p));
                let (password, salt) = (bytes(password), bytes(salt));
                kdf::scrypt(&password, &salt, costs, 32 << 20, &mut out).unwrap();
            }
            ["hkdf", name, key, salt, info, _] => {
                let (key, salt, info) = (bytes(key), bytes(salt), bytes(info));
                assert!(kdf::hkdf(alg(name), &key, &salt, &info, &mut out));
            }
            ["cipher", name, key, iv, text, _] => {
                let text = bytes(text);
                for part in [1, 7, 16, 64] {
                    let mut work = start(name, true, key, iv, None);
                    assert!(work.set_padding(false));
                    out = run(work, &text, part).0;
                    assert_eq!(out, want, "{line}");
                    let mut work = start(name, false, key, iv, None);
                    assert!(work.set_padding(false));
                    assert_eq!(run(work, &out, part).0, text, "{line}");
                }
            }
            ["aead", name, key, iv, aad, text, sealed, _] => {
                let (aad, text) = (bytes(aad), bytes(text));
                let is_ccm = Cipher::of_name(name).unwrap().mode() == Mode::Ccm;
                let part = if is_ccm { text.len() } else { 5 };
                let mut work = start(name, true, key, iv, Some(want.len()));
                assert!(work.set_aad(&aad, Some(text.len())).unwrap());
                let (got, work) = run(work, &text, part);
                assert_eq!(got, bytes(sealed), "{line}");
                out = work.tag().unwrap().to_vec();
                let mut work = start(name, false, key, iv, Some(want.len()));
                assert!(work.set_tag(&want).unwrap());
                assert!(work.set_aad(&aad, Some(text.len())).unwrap());
                assert_eq!(run(work, &got, part).0, text, "{line}");
                // a changed tag opens nothing
                let mut bad = want.clone();
                bad[0] ^= 1;
                let mut work = start(name, false, key, iv, Some(want.len()));
                assert!(work.set_tag(&bad).unwrap());
                assert!(work.set_aad(&aad, Some(text.len())).unwrap());
                let mut room = vec![0u8; work.room(got.len())];
                let first = work.update(&got, &mut room);
                assert!(first.is_err() || work.end().is_err(), "{line}");
            }
            ["wrap", name, key, iv, text, _] => {
                let text = bytes(text);
                out = run(start(name, true, key, iv, None), &text, text.len()).0;
                let back = start(name, false, key, iv, None);
                assert_eq!(run(back, &out, out.len()).0, text, "{line}");
            }
            ["ed25519", seed, public, text, _] => {
                let key = KeyData::from_raw_private(KeyType::Ed25519, &bytes(seed)).unwrap();
                let public_key =
                    KeyData::from_raw_public(KeyType::Ed25519, &bytes(public)).unwrap();
                assert_eq!(key.raw_public(false).unwrap(), bytes(public), "{line}");
                let (how, text) = (How::default(), bytes(text));
                out = sign::sign(&key, &how, &text).unwrap();
                assert!(
                    sign::verify(&public_key, &how, &text, &out).unwrap(),
                    "{line}"
                );
                assert!(
                    !sign::verify(&public_key, &how, b"other", &out).unwrap(),
                    "{line}"
                );
            }
            ["x25519", private, public, _] => {
                let private = KeyData::from_raw_private(KeyType::X25519, &bytes(private)).unwrap();
                let public = KeyData::from_raw_public(KeyType::X25519, &bytes(public)).unwrap();
                out = sign::derive(&private, &public).unwrap().to_vec();
            }
            ["ecdh", curve, private, public, _] => {
                let mut pair = Ecdh::new(Curve::of_name(curve).unwrap()).unwrap();
                pair.set_private(&bytes(private)).unwrap();
                out = pair.secret(&bytes(public)).unwrap().to_vec();
            }
            ["ecdsa", curve, name, public, text, _] => {
                let curve = Curve::of_name(curve).unwrap();
                let key = KeyData::new_ec_public(curve, &bytes(public)).unwrap();
                let signature = sign::from_p1363(&want, &key).unwrap();
                let how = How {
                    alg: Some(alg(name)),
                    ..How::default()
                };
                let text = bytes(text);
                assert!(
                    sign::verify(&key, &how, &text, &signature).unwrap(),
                    "{line}"
                );
                assert!(
                    !sign::verify(&key, &how, b"other", &signature).unwrap(),
                    "{line}"
                );
                out = sign::to_p1363(&signature, &key).unwrap();
            }
            _ => panic!("no such line: {line}"),
        }
        assert_eq!(out, want, "{line}");
    }
    assert_eq!(count, 70);
}
