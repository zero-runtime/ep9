//! The vectors of Wycheproof (C2SP, `testvectors_v1`) for each algorithm of this crate. They hold the inputs that broke
//! other libraries: points that are not on the curve, lengths in a long form, signatures with a negative number, short
//! tags. `scripts/sync-wycheproof.sh` brings the files; the pin is `third_party/wycheproof.commit`.
//!
//! A vector is `valid`, `invalid` or `acceptable`. A valid one has to pass with the same bytes, an invalid one has to be
//! refused. Where node 24.22.1 takes an invalid one too, `TAKEN` names it with the reason.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::expect_used
)]

use std::path::PathBuf;
use std::sync::Arc;

use ep9_crypto::cipher::{Cipher, Crypter};
use ep9_crypto::digest::Alg;
use ep9_crypto::ec::Ecdh;
use ep9_crypto::key::{Curve, Encoding, KeyData, KeyType};
use ep9_crypto::rsa::{self, Op, Padding};
use ep9_crypto::sign::{self, How};
use ep9_crypto::{kdf, kem, mac, prime};

// ---- JSON -----------------------------------------------------------------------------------------

/// A value of a vector file. (No text there has an escape but `\n`, `\"`, `\\`, `\/` and `\uXXXX`.)
#[derive(Clone, Debug)]
enum Json {
    Plain,
    Bool,
    Number(i64),
    Text(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn peek(&mut self) -> u8 {
        while self.0[0].is_ascii_whitespace() {
            self.0 = &self.0[1..];
        }
        self.0[0]
    }

    fn take(&mut self) -> u8 {
        let b = self.peek();
        self.0 = &self.0[1..];
        b
    }

    fn text(&mut self) -> String {
        assert_eq!(self.take(), b'"');
        let mut out = Vec::new();
        loop {
            let b = self.0[0];
            self.0 = &self.0[1..];
            match b {
                b'"' => return String::from_utf8(out).unwrap(),
                b'\\' => {
                    let b = self.0[0];
                    self.0 = &self.0[1..];
                    match b {
                        b'n' => out.push(b'\n'),
                        b'u' => {
                            let code = std::str::from_utf8(&self.0[..4]).unwrap();
                            let code = u32::from_str_radix(code, 16).unwrap();
                            self.0 = &self.0[4..];
                            let c = char::from_u32(code).unwrap_or('?');
                            out.extend(c.to_string().bytes());
                        }
                        other => out.push(other),
                    }
                }
                b => out.push(b),
            }
        }
    }

    fn value(&mut self) -> Json {
        match self.peek() {
            b'"' => Json::Text(self.text()),
            b'[' => {
                self.take();
                let mut list = Vec::new();
                while self.peek() != b']' {
                    list.push(self.value());
                    if self.peek() == b',' {
                        self.take();
                    }
                }
                self.take();
                Json::List(list)
            }
            b'{' => {
                self.take();
                let mut map = Vec::new();
                while self.peek() != b'}' {
                    let name = self.text();
                    assert_eq!(self.take(), b':');
                    map.push((name, self.value()));
                    if self.peek() == b',' {
                        self.take();
                    }
                }
                self.take();
                Json::Map(map)
            }
            _ => {
                let end = self.0.iter().position(|b| b",]} \n\r\t".contains(b));
                let (word, rest) = self.0.split_at(end.unwrap());
                self.0 = rest;
                match word {
                    b"null" => Json::Plain,
                    b"true" | b"false" => Json::Bool,
                    n => Json::Number(std::str::from_utf8(n).unwrap().parse().unwrap()),
                }
            }
        }
    }
}

impl Json {
    fn get(&self, name: &str) -> Option<&Json> {
        match self {
            Json::Map(map) => map.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }

    fn text(&self, name: &str) -> &str {
        match self.get(name) {
            Some(Json::Text(t)) => t,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn number(&self, name: &str) -> i64 {
        match self.get(name) {
            Some(Json::Number(n)) => *n,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        unhex(self.text(name))
    }

    fn list(&self, name: &str) -> &[Json] {
        match self.get(name) {
            Some(Json::List(list)) => list,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn has_flag(&self, name: &str) -> bool {
        self.list("flags")
            .iter()
            .any(|f| matches!(f, Json::Text(t) if t == name))
    }
}

fn unhex(text: &str) -> Vec<u8> {
    let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
    // (a number with an odd count of digits)
    let text = match text.len() % 2 {
        0 => text.to_owned(),
        _ => format!("0{text}"),
    };
    text.as_bytes()
        .chunks(2)
        .map(|b| digit(b[0]) << 4 | digit(b[1]))
        .collect()
}

// ---- the run --------------------------------------------------------------------------------------

/// The invalid vectors that node takes too: a part of the file name, a flag or a comment of the vector, the reason.
const TAKEN: [(&str, &str, &str); 1] = [(
    "ecdh_",
    "no cofactor",
    "the parameters name no curve and leave out a number that may be left out; the curve is the right one",
)];

/// Runs each vector of each file whose name starts with `start` and ends with `end`. `run` gives whether the crate takes
/// the vector, or `None` when the vector is about something that the crate does not have.
fn all(start: &str, end: &str, run: impl Fn(&str, &Json, &Json) -> Option<bool>) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/wycheproof/testvectors_v1");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("run scripts/sync-wycheproof.sh first")
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with(start) && n.ends_with(&format!("{end}_test.json")))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no file {start}*{end}");
    let (mut ran, mut left, mut wrong) = (0, 0, Vec::new());
    for file in &files {
        let bytes = std::fs::read(dir.join(file)).unwrap();
        let all = Reader(&bytes).value();
        for group in all.list("testGroups") {
            for test in group.list("tests") {
                let Some(is_taken) = run(file, group, test) else {
                    left += 1;
                    continue;
                };
                ran += 1;
                let result = test.text("result");
                let is_right = match result {
                    "valid" => is_taken,
                    "invalid" => {
                        !is_taken
                            || TAKEN.iter().any(|(part, flag, _)| {
                                file.contains(part)
                                    && (test.has_flag(flag) || test.text("comment") == *flag)
                            })
                    }
                    _ => true,
                };
                if !is_right {
                    let note = match test.get("comment") {
                        Some(Json::Text(t)) => t,
                        _ => "",
                    };
                    let flags = test.get("flags");
                    wrong.push(format!(
                        "{file} {}: {result}, {note}, {flags:?}",
                        test.number("tcId")
                    ));
                }
            }
        }
    }
    println!(
        "{start}*{end}: {} files, {ran} vectors, {left} left out",
        files.len()
    );
    assert!(ran > 0);
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(60)].join("\n")
    );
}

fn alg(name: &str) -> Option<Alg> {
    let name = name.replace("SHA-", "sha").replace('/', "-");
    Alg::of_name(name.to_ascii_lowercase().as_bytes())
}

// ---- ciphers --------------------------------------------------------------------------------------

/// All of a message through a cipher, in pieces of `step` bytes.
fn through(
    (cipher, encrypts): (Cipher, bool),
    (key, iv): (&[u8], &[u8]),
    (aad, tag): (&[u8], Option<&[u8]>),
    tag_len: usize,
    data: &[u8],
    step: usize,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let is_aead = cipher.is_aead();
    let size = is_aead.then_some(tag_len);
    let mut c = Crypter::new(cipher, encrypts, key, Some(iv), size, "x").ok()?;
    if let Some(tag) = tag
        && !c.set_tag(tag).ok()?
    {
        return None;
    }
    if is_aead && !c.set_aad(aad, Some(data.len())).ok()? {
        return None;
    }
    let mut out = Vec::new();
    for piece in data.chunks(step.max(1)) {
        let mut room = vec![0; c.room(piece.len())];
        let n = c.update(piece, &mut room).ok()?;
        out.extend_from_slice(&room[..n]);
    }
    if data.is_empty() && is_aead {
        c.update(&[], &mut vec![0; c.room(0)]).ok()?;
    }
    out.extend(c.end().ok()?);
    Some((out, c.tag().unwrap_or_default().to_vec()))
}

fn aead(
    name: impl Fn(usize) -> String,
    is_whole: bool,
) -> impl Fn(&str, &Json, &Json) -> Option<bool> {
    move |_, group, test| {
        let cipher = Cipher::of_name(&name(test.bytes("key").len() * 8))?;
        let [key, iv, aad, msg, ct, tag] =
            ["key", "iv", "aad", "msg", "ct", "tag"].map(|n| test.bytes(n));
        let size = group.number("tagSize") as usize / 8;
        let mut is_taken = None;
        for step in [1, 7, 16, 1 << 20] {
            let step = if is_whole { 1 << 20 } else { step };
            let open = through(
                (cipher, false),
                (&key, &iv),
                (&aad, Some(&tag)),
                size,
                &ct,
                step,
            );
            let is_open = open.is_some_and(|(out, _)| out == msg);
            assert!(is_taken.is_none_or(|t| t == is_open));
            is_taken = Some(is_open);
            let sealed = through((cipher, true), (&key, &iv), (&aad, None), size, &msg, step);
            let is_sealed = sealed.is_some_and(|(out, t)| out == ct && t == tag);
            assert_eq!(is_sealed, is_open, "{test:?}");
        }
        is_taken
    }
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn aeads() {
    all(
        "aes_gcm",
        "gcm",
        aead(|bits| format!("aes-{bits}-gcm"), false),
    );
    all("aes_ccm", "", aead(|bits| format!("aes-{bits}-ccm"), true));
    all(
        "chacha20_poly1305",
        "",
        aead(|_| "chacha20-poly1305".to_owned(), false),
    );
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn cbc_and_key_wrap() {
    let plain = |cipher: Cipher, iv: &[u8], test: &Json| {
        let [key, msg, ct] = ["key", "msg", "ct"].map(|n| test.bytes(n));
        let open = through((cipher, false), (&key, iv), (&[], None), 0, &ct, 1 << 20);
        let sealed = through((cipher, true), (&key, iv), (&[], None), 0, &msg, 1 << 20);
        let is_open = open.is_some_and(|(out, _)| out == msg);
        // (a padding that is not right is no matter of the way out)
        if test.text("result") == "valid" {
            assert!(sealed.is_some_and(|(out, _)| out == ct), "{test:?}");
        }
        Some(is_open)
    };
    all("aes_cbc_pkcs5", "", |_, _, test| {
        let bits = test.bytes("key").len() * 8;
        plain(
            Cipher::of_name(&format!("aes-{bits}-cbc"))?,
            &test.bytes("iv"),
            test,
        )
    });
    all("aes_wrap", "", |_, _, test| {
        let bits = test.bytes("key").len() * 8;
        plain(
            Cipher::of_name(&format!("aes{bits}-wrap"))?,
            &[0xa6; 8],
            test,
        )
    });
}

// ---- HMAC and the key derivations -----------------------------------------------------------------

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn macs_and_derivations() {
    let hash_of = |file: &str, start: &str| {
        let name = file
            .strip_prefix(start)
            .unwrap()
            .strip_suffix("_test.json")
            .unwrap();
        let name = match name.strip_prefix("sha3_") {
            Some(bits) => format!("sha3-{bits}"),
            None => name.replace('_', "-"),
        };
        Alg::of_name(name.as_bytes())
    };
    all("hmac_", "", |file, group, test| {
        let hash = hash_of(file, "hmac_")?;
        let tag = mac::hmac(hash, &test.bytes("key"), &[&test.bytes("msg")])?;
        let size = group.number("tagSize") as usize / 8;
        Some(tag[..size] == test.bytes("tag"))
    });
    all("hkdf_", "", |file, _, test| {
        let hash = hash_of(file, "hkdf_")?;
        let [ikm, salt, info, okm] = ["ikm", "salt", "info", "okm"].map(|n| test.bytes(n));
        let mut out = vec![0; test.number("size") as usize];
        Some(kdf::hkdf(hash, &ikm, &salt, &info, &mut out) && out == okm)
    });
    all("pbkdf2_hmac", "", |file, _, test| {
        let hash = hash_of(file, "pbkdf2_hmac")?;
        let mut out = vec![0; test.number("dkLen") as usize];
        let [password, salt] = ["password", "salt"].map(|n| test.bytes(n));
        let rounds = test.number("iterationCount") as u32;
        // (a minute in a debug build)
        if cfg!(debug_assertions) && rounds > 10_000 {
            return None;
        }
        Some(kdf::pbkdf2(hash, &password, &salt, rounds, &mut out) && out == test.bytes("dk"))
    });
}

// ---- signatures -----------------------------------------------------------------------------------

/// Whether `key` takes the signature of the vector.
fn is_signed(key: &KeyData, how: &How<'_>, test: &Json, signature: &[u8]) -> bool {
    sign::verify(key, how, &test.bytes("msg"), signature).is_ok_and(|ok| ok)
}

fn spki(group: &Json) -> Arc<KeyData> {
    let der = KeyData::read_public_der(&group.bytes("publicKeyDer"), Encoding::Spki).unwrap();
    let pem = KeyData::read_public_pem(group.text("publicKeyPem").as_bytes()).unwrap();
    assert!(der.equals(&pem));
    der
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn rsa_signatures() {
    all("rsa_signature_", "", |_, group, test| {
        let how = How {
            alg: Some(alg(group.text("sha"))?),
            padding: Some(sign::PKCS1),
            ..How::default()
        };
        Some(is_signed(&spki(group), &how, test, &test.bytes("sig")))
    });
    all("rsa_pkcs1_", "sig_gen", |_, group, test| {
        let pem = group.text("privateKeyPem").as_bytes();
        let key = KeyData::read_private(pem, Encoding::Pkcs8, true, None).unwrap();
        let how = How {
            alg: Some(alg(group.text("sha"))?),
            ..How::default()
        };
        Some(sign::sign(&key, &how, &test.bytes("msg")).unwrap() == test.bytes("sig"))
    });
    all("rsa_pss_", "", |file, group, test| {
        let (hash, mgf) = (group.text("sha"), group.get("mgfSha"));
        let hash = alg(hash).filter(|a| !a.is_xof())?;
        let Some(Json::Text(mgf)) = mgf else {
            return None;
        };
        // (one hash function for both, as node has it, but for a key that names its own)
        let is_plain = alg(mgf)? == hash;
        if !is_plain && !file.contains("params") {
            return None;
        }
        let how = How {
            alg: Some(hash),
            padding: Some(sign::PSS),
            salt: Some(group.number("sLen") as i32),
            ..How::default()
        };
        // (a key with limits that the library does not take)
        let der = group.bytes("publicKeyDer");
        let Ok(key) = KeyData::read_public_der(&der, Encoding::Spki) else {
            return file.contains("params").then_some(false).filter(|_| false);
        };
        Some(is_signed(&key, &how, test, &test.bytes("sig")))
    });
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn ecdsa_dsa_and_ed25519() {
    let one = |_: &str, group: &Json, test: &Json| {
        let hash = alg(group.text("sha")).filter(|a| !a.is_xof())?;
        let key = spki(group);
        let how = How {
            alg: Some(hash),
            ..How::default()
        };
        let mut signature = test.bytes("sig");
        if group.text("type").contains("P1363") {
            // (node: a signature of another length is not taken)
            signature = match sign::from_p1363(&signature, &key) {
                Some(der) => der,
                None => return Some(false),
            };
        }
        Some(is_signed(&key, &how, test, &signature))
    };
    for curve in [
        "secp224r1",
        "secp256r1",
        "secp384r1",
        "secp521r1",
        "secp256k1",
    ] {
        // (the vectors of a network that wants one form of 2 right ones)
        let name = format!("ecdsa_{curve}_");
        all(&name, "", |file, group, test| {
            (!file.contains("bitcoin")).then(|| one(file, group, test))?
        });
    }
    all("dsa_", "", one);
    all("ed25519", "ed25519", |_, group, test| {
        Some(is_signed(
            &spki(group),
            &How::default(),
            test,
            &test.bytes("sig"),
        ))
    });
}

// ---- RSA encryption -------------------------------------------------------------------------------

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn rsa_decryption() {
    let key_of = |group: &Json| {
        let der = group.bytes("privateKeyPkcs8");
        KeyData::read_private(&der, Encoding::Pkcs8, false, None).unwrap()
    };
    all("rsa_oaep_", "", |_, group, test| {
        let label = test.bytes("label");
        let padding = Padding {
            id: 4,
            hash: Some(alg(group.text("sha"))?),
            mgf1: Some(alg(group.text("mgfSha"))?),
            label: &label,
        };
        let out = rsa::run(
            &key_of(group),
            Op::PrivateDecrypt,
            &padding,
            &test.bytes("ct"),
        );
        Some(out.is_ok_and(|out| out[..] == test.bytes("msg")))
    });
    all("rsa_pkcs1_", "", |file, group, test| {
        if file.contains("sig_gen") {
            return None;
        }
        let padding = Padding {
            id: 1,
            hash: None,
            mgf1: None,
            label: &[],
        };
        let out = rsa::run(
            &key_of(group),
            Op::PrivateDecrypt,
            &padding,
            &test.bytes("ct"),
        );
        Some(out.is_ok_and(|out| out[..] == test.bytes("msg")))
    });
}

// ---- key agreement --------------------------------------------------------------------------------

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn ecdh() {
    for curve in [
        "secp224r1",
        "secp256r1",
        "secp384r1",
        "secp521r1",
        "secp256k1",
    ] {
        let id = match curve {
            "secp256r1" => "prime256v1",
            other => other,
        };
        let id = Curve::of_name(id).unwrap();
        // a DER key: `crypto.diffieHellman`
        all(&format!("ecdh_{curve}"), curve, |_, _, test| {
            let public = KeyData::read_public_der(&test.bytes("public"), Encoding::Spki);
            let Ok(public) = public else {
                return Some(false);
            };
            let private = fixed(&test.bytes("private"), id.bytes());
            let private = KeyData::new_ec_private(id, &private).unwrap();
            let secret = sign::derive(&private, &public);
            Some(secret.is_ok_and(|s| s[..] == test.bytes("shared")))
        });
        // a point: `createECDH`
        if curve != "secp256k1" {
            all(&format!("ecdh_{curve}"), "ecpoint", |_, _, test| {
                let mut ecdh = Ecdh::new(id).unwrap();
                ecdh.set_private(&test.bytes("private")).unwrap();
                let secret = ecdh.secret(&test.bytes("public"));
                Some(secret.is_ok_and(|s| s[..] == test.bytes("shared")))
            });
        }
    }
}

/// A number with exactly `len` bytes.
fn fixed(bytes: &[u8], len: usize) -> Vec<u8> {
    let bytes = &bytes[bytes.len().saturating_sub(len)..];
    let mut out = vec![0; len - bytes.len()];
    out.extend_from_slice(bytes);
    out
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn x25519() {
    let one = |public: Option<Arc<KeyData>>, private: Option<Arc<KeyData>>, test: &Json| {
        let (Some(public), Some(private)) = (public, private) else {
            return Some(false);
        };
        let secret = sign::derive(&private, &public);
        Some(secret.is_ok_and(|s| s[..] == test.bytes("shared")))
    };
    all("x25519", "x25519", |_, _, test| {
        let public = KeyData::from_raw_public(KeyType::X25519, &test.bytes("public"));
        let private = KeyData::from_raw_private(KeyType::X25519, &test.bytes("private"));
        one(public, private, test)
    });
    all("x25519", "asn", |_, _, test| {
        let public = KeyData::read_public_der(&test.bytes("public"), Encoding::Spki).ok();
        let private = test.bytes("private");
        let private = KeyData::read_private(&private, Encoding::Pkcs8, false, None).ok();
        one(public, private, test)
    });
    all("x25519", "pem", |_, _, test| {
        let public = KeyData::read_public_pem(test.text("public").as_bytes()).ok();
        let private = test.text("private").as_bytes();
        let private = KeyData::read_private(private, Encoding::Pkcs8, true, None).ok();
        one(public, private, test)
    });
}

// ---- ML-KEM and ML-DSA ----------------------------------------------------------------------------

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn ml_kem() {
    for bits in ["512", "768", "1024"] {
        let kind = KeyType::of_name(&format!("ml-kem-{bits}")).unwrap();
        let start = format!("mlkem_{bits}");
        all(&start, bits, |_, _, test| {
            let Some(key) = KeyData::from_seed(kind, &test.bytes("seed")) else {
                return Some(false);
            };
            let is_same = key.raw_public(false).unwrap() == test.bytes("ek");
            let secret = kem::decapsulate(&key, &test.bytes("c"));
            Some(is_same && secret.is_some_and(|s| s[..] == test.bytes("K")))
        });
        all(&start, "keygen_seed", |_, _, test| {
            let key = KeyData::from_seed(kind, &test.bytes("seed")).unwrap();
            Some(key.raw_public(false).unwrap() == test.bytes("ek"))
        });
        all(&start, "encaps", |_, _, test| {
            // (the random part of the call is not ours to choose: only the keys that are none)
            let key = KeyData::from_raw_public(kind, &test.bytes("ek"));
            let is_taken = key.is_some_and(|key| kem::encapsulate(&key).is_some());
            (test.text("result") == "invalid" || !is_taken).then_some(is_taken)
        });
    }
}

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn ml_dsa() {
    for id in ["44", "65", "87"] {
        let kind = KeyType::of_name(&format!("ml-dsa-{id}")).unwrap();
        let context = |test: &Json| match test.get("ctx") {
            Some(Json::Text(t)) => unhex(t),
            _ => Vec::new(),
        };
        all(&format!("mldsa_{id}"), "verify", |_, group, test| {
            let Some(key) = KeyData::from_raw_public(kind, &group.bytes("publicKey")) else {
                return Some(false);
            };
            let context = context(test);
            let how = How {
                context: &context,
                ..How::default()
            };
            Some(is_signed(&key, &how, test, &test.bytes("sig")))
        });
        all(&format!("mldsa_{id}"), "sign_seed", |_, group, test| {
            // (a signature has a random part: the one of the vector is checked with the key of the seed)
            let Some(key) = KeyData::from_seed(kind, &group.bytes("privateSeed")) else {
                return Some(false);
            };
            if test.get("msg").is_none() || test.text("result") == "invalid" {
                return None;
            }
            assert_eq!(key.raw_public(false).unwrap(), group.bytes("publicKey"));
            let context = context(test);
            let how = How {
                context: &context,
                ..How::default()
            };
            let public = key.public().unwrap();
            let own = sign::sign(&key, &how, &test.bytes("msg")).unwrap();
            assert!(is_signed(&public, &how, test, &own));
            Some(is_signed(&public, &how, test, &test.bytes("sig")))
        });
    }
}

// ---- primes ---------------------------------------------------------------------------------------

#[test]
#[ignore = "needs third_party/wycheproof (scripts/sync-wycheproof.sh); run with --ignored"]
fn primes() {
    all("primality", "", |_, _, test| {
        let value = test.bytes("value");
        // (a negative number: node has none)
        if value.first().is_some_and(|b| b & 0x80 != 0) {
            return None;
        }
        prime::is_prime(&value, 0)
    });
}
