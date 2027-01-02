//! The own hash functions, HMAC, PBKDF2 and HKDF against the values of node in `data/node.txt` (`data/make.cjs`).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use ep9_crypto::digest::{Alg, Sum};
use ep9_crypto::{kdf, keccak, mac};

fn ptn(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn alg(name: &str) -> Alg {
    Alg::of_name(name.as_bytes()).unwrap()
}

#[test]
fn the_same_as_node() {
    let n = |text: &str| text.parse::<usize>().unwrap();
    let mut count = 0;
    for line in include_str!("data/node.txt").lines() {
        let parts: Vec<&str> = line.split(' ').collect();
        let want = *parts.last().unwrap();
        let mut out = vec![0u8; want.len() / 2];
        match parts[..] {
            ["digest" | "xof", name, len, _] => {
                let data = ptn(n(len));
                // (in 2 parts, with a saved state between them)
                let (a, b) = data.split_at(data.len() / 3);
                let mut sum = Sum::new(alg(name));
                sum.update(a);
                let mut sum = Sum::load(alg(name), &sum.save()).unwrap();
                sum.update(b);
                sum.finish_into(&mut out);
            }
            ["hmac", name, key, len, _] => {
                out = mac::hmac(alg(name), &ptn(n(key)), &[&ptn(n(len))])
                    .unwrap()
                    .to_vec();
            }
            ["pbkdf2", name, rounds, _] => {
                assert!(kdf::pbkdf2(
                    alg(name),
                    &ptn(9),
                    &ptn(21),
                    n(rounds) as u32,
                    &mut out
                ));
            }
            ["hkdf", name, _] => {
                assert!(kdf::hkdf(alg(name), &ptn(40), &ptn(13), &ptn(10), &mut out));
            }
            ["sponge", name, len, custom, _] => {
                let (data, custom) = (ptn(n(len)), ptn(n(custom)));
                let is_256 = name.ends_with("256");
                match name {
                    "TurboSHAKE128" => keccak::turboshake(false, 0x1f, &data, &mut out),
                    "TurboSHAKE256" => keccak::turboshake(true, 7, &data, &mut out),
                    "KT128" | "KT256" => keccak::kangaroo(is_256, &data, &custom, &mut out),
                    _ => keccak::cshake(is_256, &[], &custom, &data, &mut out),
                }
            }
            _ => panic!("{line}"),
        }
        assert_eq!(hex(&out), want, "{}", &line[..line.len().min(60)]);
        count += 1;
    }
    assert!(count == 1066, "{count} lines");
}

/// RFC 1320, A.5 (node has no md4 with its own OpenSSL).
#[test]
fn md4() {
    for (data, want) in [
        ("", "31d6cfe0d16ae931b73c59d7e0c089c0"),
        ("abc", "a448017aaf21d8525fc10ae87aa6729d"),
        (
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "e33b4ddc9c38f2199c3e7b164fcc0536",
        ),
    ] {
        let mut sum = Sum::new(Alg::Md4);
        sum.update(data.as_bytes());
        let (bytes, size) = sum.finish();
        assert_eq!(hex(&bytes[..size]), want);
    }
}
