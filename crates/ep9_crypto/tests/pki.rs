//! Chains of certificates, keys and PKCS #12 files, as `node:tls` uses them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use ep9_crypto::digest::Alg;
use ep9_crypto::key::{Encoding, KeyData, KeyType, Pss, ReadError};
use ep9_crypto::new_key::{NewKey, generate};
use ep9_crypto::pki::{
    Cert, Purpose, Store, certs_from_pem, chain_from_pem, crls_from_pem, pkcs12, private_key_pkcs8,
    verify,
};
use ep9_crypto::sign::{self, How};
use ep9_crypto::x509::Match;

fn data(name: &str) -> Vec<u8> {
    let lines = include_str!("data/pki.txt").lines();
    let hex = lines
        .filter_map(|line| line.split_once(' '))
        .find(|(n, _)| *n == name)
        .unwrap()
        .1;
    unhex(hex)
}

fn unhex(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect()
}

fn cert(name: &str) -> Cert {
    Cert::from_der(&data(name)).unwrap()
}

#[test]
fn a_chain_is_checked() {
    let (leaf, ca, other) = (cert("agent1"), cert("ca1"), cert("ca2"));
    let (from, to) = (
        leaf.valid_time(false).unwrap(),
        leaf.valid_time(true).unwrap(),
    );
    let now = from + 1000;
    let mut store = Store::new();
    let name = |store: &Store, rest: &[Cert], now: i64| {
        let (verdict, chain) = verify(store, &leaf, rest, now, Purpose::Server);
        assert_eq!(verdict.code == 0, verdict.name == "OK");
        assert!(chain[0].same(&leaf));
        (verdict.name, chain.len())
    };
    store.add(&other);
    assert_eq!(
        name(&store, &[], now),
        ("UNABLE_TO_VERIFY_LEAF_SIGNATURE", 1)
    );
    // an issuer that the peer sends is not trusted for that
    assert_eq!(
        name(&store, std::slice::from_ref(&ca), now),
        ("SELF_SIGNED_CERT_IN_CHAIN", 2)
    );
    store.add(&ca);
    assert_eq!(name(&store, &[], now), ("OK", 2));
    assert_eq!(name(&store, std::slice::from_ref(&ca), now), ("OK", 2));
    assert_eq!(name(&store, &[], to + 1).0, "CERT_HAS_EXPIRED");
    assert_eq!(name(&store, &[], from - 1000).0, "CERT_NOT_YET_VALID");
    assert!(store.issuer_of(&leaf).unwrap().same(&ca));
    assert!(leaf.is_issued_by(&ca) && !leaf.is_issued_by(&other) && ca.is_self_signed());
    assert!(leaf.verify_with(&ca.key().unwrap()) && !leaf.verify_with(&other.key().unwrap()));
    // a certificate with one changed bit
    let mut bytes = data("agent1");
    let at = bytes.len() - 5;
    bytes[at] ^= 1;
    let changed = Cert::from_der(&bytes).unwrap();
    assert!(!changed.verify_with(&ca.key().unwrap()));
    assert_ne!(
        verify(&store, &changed, &[], now, Purpose::Server).0.code,
        0
    );
    assert_ne!(
        changed.fingerprint(Alg::Sha256),
        leaf.fingerprint(Alg::Sha256)
    );
}

#[test]
fn no_part_of_a_file_is_read_past_its_end() {
    // Each file cut at each place, and with each byte changed in turn: an error or a value, never a crash.
    for name in ["agent1", "pfx"] {
        let bytes = data(name);
        let read = |bytes: &[u8]| {
            if name == "pfx" {
                let _ = pkcs12(bytes, Some(b""));
            } else if let Ok(cert) = Cert::from_der(bytes) {
                let _ = (
                    cert.name_lines(true),
                    cert.name_parts(false),
                    cert.subject_alt_name(),
                );
                let _ = (
                    cert.info_access(),
                    cert.key_usage(),
                    cert.serial_number(),
                    cert.valid_text(true),
                );
                let _ = (
                    cert.key().is_ok(),
                    cert.signature_oid(),
                    cert.is_ca(),
                    cert.pem(),
                );
            }
        };
        for end in (0..bytes.len()).step_by(7) {
            read(&bytes[..end]);
        }
        for at in (0..bytes.len()).step_by(3) {
            let mut bytes = bytes.clone();
            bytes[at] ^= 0x81;
            read(&bytes);
        }
    }
}

#[test]
fn keys_in_all_forms() {
    let p12 = pkcs12(&data("pfx"), Some(b"")).unwrap();
    assert!(p12.cert.is_some() && p12.chain.is_empty());
    let key = KeyData::read_private(&p12.key.unwrap(), Encoding::Pkcs8, false, None).unwrap();
    assert!(p12.cert.unwrap().check_private_key(&key));
    assert!(pkcs12(&data("pfx"), Some(b"wrong")).is_err());
    let rsa = NewKey::Rsa {
        bits: 1030,
        exponent: 65537,
    };
    let pss = NewKey::RsaPss {
        bits: 1024,
        exponent: 65537,
        limits: None,
    };
    for what in [
        rsa,
        pss,
        NewKey::Plain(KeyType::Ed25519),
        NewKey::DhGroup("modp5".to_owned()),
    ] {
        let key = generate(&what).unwrap();
        let plain = key.write_private(Encoding::Pkcs8, false, None).unwrap();
        for is_pem in [true, false] {
            let secret = Some(("aes-256-cbc", &b"open"[..]));
            let sealed = key.write_private(Encoding::Pkcs8, is_pem, secret).unwrap();
            assert_eq!(*private_key_pkcs8(&sealed, Some(b"open")).unwrap(), *plain);
            assert!(private_key_pkcs8(&sealed, Some(b"shut")).is_err());
            let none = KeyData::read_private(&sealed, Encoding::Pkcs8, is_pem, None);
            assert!(matches!(none, Err(ReadError::NeedPassphrase)), "{is_pem}");
        }
        let public = key.write_public(Encoding::Spki, false).unwrap();
        let back = KeyData::read_public_der(&public, Encoding::Spki).unwrap();
        assert!(back.equals(&key.public().unwrap()) && !back.equals(&key));
        // (a key cut in the middle)
        for end in (0..plain.len()).step_by(5) {
            assert!(private_key_pkcs8(&plain[..end], None).is_err());
        }
    }
}

/// A private RSA key with one wrong part: no key if n is not p * q, and never a wrong signature. (The library checks a
/// signature before it gives it; `is_sound` in `ffi/pkey.rs` counts on that.)
#[test]
fn a_wrong_part_of_an_rsa_key_gives_no_wrong_signature() {
    let bits = 2048;
    let exponent = 65537;
    let key = generate(&NewKey::Rsa { bits, exponent }).unwrap();
    let parts = key.rsa_parts().unwrap();
    let how = How {
        alg: Some(Alg::Sha256),
        ..How::default()
    };
    let mut good = 0;
    for wrong in 0..=parts.len() {
        let mut bytes: Vec<Vec<u8>> = parts.iter().map(|(_, b)| b.to_vec()).collect();
        if let Some(part) = bytes.get_mut(wrong) {
            *part.last_mut().unwrap() ^= 4;
        }
        // (the letters: n, e, d, p, q, dp, dq, qi)
        let of = |name: &str| {
            let at = parts.iter().position(|(letter, _)| *letter == name);
            bytes[at.unwrap()].as_slice()
        };
        let private = ["d", "p", "q", "dp", "dq", "qi"].map(of);
        let name = parts.get(wrong).map_or("", |part| part.0);
        let Some(other) = KeyData::new_rsa([of("n"), of("e")], Some(private)) else {
            assert!(["n", "p", "q"].contains(&name), "{name}");
            continue;
        };
        if let Ok(signature) = sign::sign(&other, &how, b"text") {
            assert!(
                sign::verify(&key, &how, b"text", &signature).unwrap(),
                "{name}"
            );
            good += 1;
        }
    }
    assert!(good >= 1);
}

/// `data/chains.txt`: certificates and lists of withdrawn ones that openssl made, good and bad, and what a TLS client of
/// node 24.22.1 said of each chain: `? leaf, the rest of the chain, what is trusted, lists, authorizationError`.
#[test]
fn each_chain_gets_the_answer_of_node() {
    let all = include_str!("data/chains.txt");
    let text = |name: &str| {
        let mut lines = all.lines().filter_map(|line| line.split_once(' '));
        lines.find(|(n, _)| *n == name).unwrap().1
    };
    let certs = |names: &str| -> Vec<Cert> {
        let names = names.split('+').filter(|n| *n != "-");
        names
            .map(|n| Cert::from_der(&unhex(text(&format!("{n}.crt")))).unwrap())
            .collect()
    };
    // 2027-01-02
    let now = 1_798_848_000;
    let (mut count, mut wrong) = (0, Vec::new());
    for line in all.lines().filter_map(|line| line.strip_prefix("? ")) {
        let [leaf, rest, trusted, lists, want] = line.split(' ').collect::<Vec<_>>()[..] else {
            continue;
        };
        let mut store = Store::new();
        for cert in certs(trusted) {
            store.add(&cert);
        }
        for list in lists.split('+').filter(|n| *n != "-") {
            let body = text(&format!("{list}.crl"));
            let pem = format!("-----BEGIN X509 CRL-----\n{body}\n-----END X509 CRL-----\n");
            store.add_crl(&crls_from_pem(pem.as_bytes()).unwrap()[0]);
        }
        let (verdict, _) = verify(&store, &certs(leaf)[0], &certs(rest), now, Purpose::Server);
        let name = verdict.name;
        // (aws-lc does not look at an issuer that may not sign certificates; OpenSSL names that)
        let want = match leaf {
            "leafnosign" => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            _ => want,
        };
        // (2 trusted issuers with one name: the sort of the system says which one the library tries. The right one is
        // right)
        let is_either = line.starts_with("leaf - fake+root ") && name == "OK";
        if name != want && !is_either {
            wrong.push(format!("{line}: {name} {}", verdict.message));
        }
        count += 1;
    }
    assert_eq!(count, 48);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_key_of_a_pkcs12_file_keeps_its_limits() {
    let p12 = pkcs12(&data("psspfx"), Some(b"x")).unwrap();
    let key = KeyData::read_private(&p12.key.unwrap(), Encoding::Pkcs8, false, None).unwrap();
    let pss = Pss {
        hash: Alg::Sha256,
        mgf1: Alg::Sha1,
        salt: 24,
    };
    assert_eq!(key.key_type(), Some(KeyType::RsaPss));
    assert_eq!(key.details().pss, Some(pss));
    assert_eq!(p12.cert.unwrap().key().unwrap().details().pss, Some(pss));
    let how = |alg| How {
        alg: Some(alg),
        ..How::default()
    };
    assert!(sign::sign(&key, &how(Alg::Sha256), b"text").is_ok());
    assert!(sign::sign(&key, &how(Alg::Sha512), b"text").is_err());
}

/// The library takes no key file with more than 100 million rounds, and so do we: the file says how long the work is.
#[test]
fn a_key_file_cannot_ask_for_any_work() {
    let read = KeyData::read_private(&data("rounds"), Encoding::Pkcs8, false, Some(b"x"));
    assert!(matches!(read, Err(ReadError::Failed(_))));
}

#[test]
fn an_empty_name_is_no_name_of_a_certificate() {
    for name in ["agent1", "ca1"] {
        assert_eq!(cert(name).check_host(b"", 0), Match::No);
        assert_eq!(cert(name).check_email(b"", 0), Match::No);
    }
}

#[test]
fn pem_strict_parsing_matches_openssl() {
    let base = cert("agent1");
    let pem = String::from_utf8(base.pem().unwrap()).unwrap();
    assert!(Cert::parse(pem.as_bytes()).unwrap().same(&base));

    // Trailing garbage on the END line must fail with BAD_END_LINE.
    let trailing = pem.replace(
        "-----END CERTIFICATE-----",
        "-----END CERTIFICATE-----TRAILING",
    );
    let err = Cert::parse(trailing.as_bytes()).err().unwrap();
    assert_eq!(&*err.code, "ERR_OSSL_PEM_BAD_END_LINE", "{err:?}");

    // Missing newline before the END line must fail with BAD_END_LINE.
    let no_nl_end = pem.replace("\n-----END CERTIFICATE-----", "-----END CERTIFICATE-----");
    let err = Cert::parse(no_nl_end.as_bytes()).err().unwrap();
    assert_eq!(&*err.code, "ERR_OSSL_PEM_BAD_END_LINE", "{err:?}");

    // Form feeds and vertical tabs inside the base64 body must fail with BAD_BASE64_DECODE.
    let mid = pem.len() / 2;
    let formfeeds = format!("{}\x0c\x0c\x0c\x0c{}", &pem[..mid], &pem[mid..]);
    let err = Cert::parse(formfeeds.as_bytes()).err().unwrap();
    assert_eq!(&*err.code, "ERR_OSSL_PEM_BAD_BASE64_DECODE", "{err:?}");

    let vtabs = format!("{}\x0b\x0b\x0b\x0b{}", &pem[..mid], &pem[mid..]);
    let err = Cert::parse(vtabs.as_bytes()).err().unwrap();
    assert_eq!(&*err.code, "ERR_OSSL_PEM_BAD_BASE64_DECODE", "{err:?}");

    // 4 spaces in the base64 body and trailing spaces/tabs after END line must still parse.
    let spaces4 = format!("{}    {}", &pem[..mid], &pem[mid..]);
    assert!(Cert::parse(spaces4.as_bytes()).unwrap().same(&base));

    let trailing_ws = pem.replace(
        "-----END CERTIFICATE-----\n",
        "-----END CERTIFICATE-----   \t\n",
    );
    assert!(Cert::parse(trailing_ws.as_bytes()).unwrap().same(&base));
}

#[test]
fn certs_from_pem_reads_multiple_and_rejects_broken_trailing_block() {
    let a = String::from_utf8(cert("agent1").pem().unwrap()).unwrap();
    let b = String::from_utf8(cert("ca1").pem().unwrap()).unwrap();
    let pair = format!("{a}{b}");
    let parsed = certs_from_pem(pair.as_bytes()).unwrap();
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].same(&cert("agent1")));
    assert!(parsed[1].same(&cert("ca1")));

    // A valid first block followed by a malformed second block: `chain_from_pem` (used by `cert`)
    // rejects the broken block, while `certs_from_pem` (used by `ca`) keeps the valid prefix.
    let broken =
        format!("{a}-----BEGIN CERTIFICATE-----\n!!!!not-base64!!!!\n-----END CERTIFICATE-----\n");
    assert!(chain_from_pem(broken.as_bytes()).is_err());
    let prefix = certs_from_pem(broken.as_bytes()).unwrap();
    assert_eq!(prefix.len(), 1);
    assert!(prefix[0].same(&cert("agent1")));
}

#[test]
fn pkcs12_nul_passphrase_fails_with_incorrect_password() {
    // Embedded NUL must never truncate to "" or "x", and must report Failed(INCORRECT_PASSWORD)
    // with non-empty reason/message rather than an empty-queue error.
    for (fixture, pass) in [("pfx", &b"\0tail"[..]), ("psspfx", &b"x\0tail"[..])] {
        let err = pkcs12(&data(fixture), Some(pass)).err().unwrap();
        assert_eq!(&*err.code, "ERR_OSSL_INCORRECT_PASSWORD", "{err:?}");
        assert!(!err.reason.is_empty(), "{err:?}");
        assert!(!err.message.is_empty(), "{err:?}");

        let raw = ep9_crypto::pkcs12::read(&data(fixture), Some(pass));
        assert!(
            matches!(raw, Err(ep9_crypto::pkcs12::Problem::Failed(ref e)) if &*e.code == "ERR_OSSL_INCORRECT_PASSWORD"),
            "{fixture}"
        );
    }
    // Invalid PKCS#12 bytes still report NotRecognized even when passphrase contains a NUL.
    let raw = ep9_crypto::pkcs12::read(b"not-a-p12", Some(b"a\0b"));
    assert!(matches!(
        raw,
        Err(ep9_crypto::pkcs12::Problem::NotRecognized(_))
    ));
}
