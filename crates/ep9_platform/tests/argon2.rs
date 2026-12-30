//! Integration tests for `ep9_platform::argon2`: RFC 9106 vectors, OpenSSL/Node KAT vectors,
//! cross-backend parity (`Backend::ALL` and `Blake2bBackend::ALL`), workspace reuse, secure
//! wiping, multi-lane/thread independence, and OOM handling.

use ep9_platform::argon2::{
    Algorithm, Argon2, Backend, Blake2bBackend, Error, Memory, Params, TagLen, Version,
    blake2b_long_with_backend, blake2b_with_backend, constant_time_eq, detected_backend,
    detected_blake2b_backend, hash_with_backend,
};

fn decode_hex(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    let bytes = hex.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &[hi_b, lo_b] in bytes.as_chunks::<2>().0 {
        let hi = (hi_b as char).to_digit(16).expect("hex hi");
        let lo = (lo_b as char).to_digit(16).expect("hex lo");
        out.push(((hi << 4) | lo) as u8);
    }
    out
}

#[test]
fn rfc_9106_test_vectors() {
    let pwd = [0x01u8; 32];
    let salt = [0x02u8; 16];
    let secret = [0x03u8; 8];
    let ad = [0x04u8; 12];
    let params = Params::builder()
        .memory(Memory::kib(32))
        .passes(3)
        .lanes(4)
        .tag_len(TagLen::bytes(32))
        .build()
        .expect("RFC 9106 params");

    let cases = [
        (
            Algorithm::Argon2d,
            "512b391b6f1162975371d30919734294f868e3be3984f3c1a13a4db9fabe4acb",
        ),
        (
            Algorithm::Argon2i,
            "c814d9d1dc7f37aa13f0d77f2494bda1c8de6b016dd388d29952a4c4672b6ce8",
        ),
        (
            Algorithm::Argon2id,
            "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659",
        ),
    ];

    for (alg, want_hex) in cases {
        let want = decode_hex(want_hex);
        let got = Argon2::new(alg, Version::V0x13, params)
            .hash_with_ad(&pwd, &salt, &secret, &ad)
            .expect("hash");
        assert_eq!(got, want, "default backend mismatch for {alg:?}");

        for &backend in Backend::ALL {
            if !backend.is_available() {
                continue;
            }
            let mut buf = [0u8; 32];
            // SAFETY: checked `backend.is_available()` immediately above.
            unsafe {
                hash_with_backend(
                    backend,
                    alg,
                    Version::V0x13,
                    &params,
                    &pwd,
                    &salt,
                    &secret,
                    &ad,
                    &mut buf,
                )
            }
            .expect("backend hash");
            assert_eq!(
                buf.as_slice(),
                want.as_slice(),
                "{backend} mismatch for {alg:?}"
            );
        }
    }
}

#[test]
fn openssl_and_node_kat_vectors() {
    let message = [0x01u8; 32];
    let nonce = [0x02u8; 16];

    struct Case<'a> {
        alg: Algorithm,
        pwd: &'a [u8],
        salt: &'a [u8],
        p: u32,
        t: u32,
        m: u32,
        tag_len: usize,
        want_hex: &'a str,
    }

    let cases = [
        Case {
            alg: Algorithm::Argon2d,
            pwd: b"1234567890",
            salt: b"saltsalt",
            p: 1,
            t: 3,
            m: 8,
            tag_len: 64,
            want_hex: "d16ad773b1c6400d3193bc3e66271603e9de72bace20af3f89c236f5434cdec9\
                       9072ddfc6b9c77ea9f386c0e8d7cb0c37cec6ec3277a22c92d5be58ef67c7eaa",
        },
        Case {
            alg: Algorithm::Argon2id,
            pwd: b"",
            salt: &nonce,
            p: 4,
            t: 3,
            m: 32,
            tag_len: 32,
            want_hex: "0a34f1abde67086c82e785eaf17c68382259a264f4e61b91cd2763cb75ac189a",
        },
        Case {
            alg: Algorithm::Argon2i,
            pwd: &message,
            salt: &nonce,
            p: 4,
            t: 3,
            m: 32,
            tag_len: 32,
            want_hex: "a9a7510e6db4d588ba3414cd0e094d480d683f97b9ccb612a544fe8ef65ba8e0",
        },
        Case {
            alg: Algorithm::Argon2id,
            pwd: &message,
            salt: &nonce,
            p: 4,
            t: 3,
            m: 32,
            tag_len: 32,
            want_hex: "03aab965c12001c9d7d0d2de33192c0494b684bb148196d73c1df1acaf6d0c2e",
        },
        Case {
            alg: Algorithm::Argon2d,
            pwd: b"1234567890",
            salt: b"saltsalt",
            p: 2,
            t: 3,
            m: 65536,
            tag_len: 64,
            want_hex: "5ca0ab135de1241454840172696c301c7b8fd99a788cd11cf9699044cadf7fca\
                       0a6e3762cb3043a71adf6553db3fd7925101b0ccf8868b098492a4addb2486bc",
        },
        Case {
            alg: Algorithm::Argon2d,
            pwd: b"1234567890",
            salt: b"saltsalt",
            p: 2,
            t: 3,
            m: 65536,
            tag_len: 128,
            want_hex: "a86c83a19f0b234ecba8c275d16d059153f961e4c39ec9b1be98b3e73d791789\
                       363682443ad594334048634e91c493affed0bc29fd329a0e553c00149d6db19a\
                       f4e4a354aec14dbd575d78ba87d4a4bc4746666e7a4e6ee1572bbffc2eba308a\
                       2d825cb7b41fde3a95d5cff0dfa2d0fdd636b32aea8b4a3c532742d330bd1b90",
        },
    ];

    for c in cases {
        let params = Params::builder()
            .memory(Memory::kib(u64::from(c.m)))
            .passes(c.t)
            .lanes(c.p)
            .tag_len(TagLen::bytes(c.tag_len as u64))
            .build()
            .expect("valid params");
        let got = Argon2::new(c.alg, Version::V0x13, params)
            .hash(c.pwd, c.salt)
            .expect("hash");
        assert_eq!(got, decode_hex(c.want_hex));
    }
}

#[test]
fn all_available_backends_match_scalar_across_edge_shapes() {
    // Covers minimum m=8*p, prime m_cost, non-power-of-two lanes, multi-address-block
    // segment_length > 128 (m=1024, p=1), both versions, and all 3 algorithms.
    let grid = [
        (8u32, 1u32, 1u32),
        (8, 3, 1),
        (16, 2, 2),
        (24, 2, 3),
        (32, 2, 4),
        (57, 2, 3),
        (256, 2, 3),
        (1024, 2, 1),
        (1024, 2, 4),
    ];
    let available: Vec<Backend> = Backend::ALL
        .iter()
        .copied()
        .filter(|b| b.is_available())
        .collect();
    assert!(available.contains(&Backend::Scalar));
    let chosen = detected_backend();
    assert!(chosen.is_available());
    eprintln!(
        "argon2 detected fill_block={chosen} blake2b={} available={available:?}",
        detected_blake2b_backend()
    );

    for &(m, t, p) in &grid {
        for alg in [Algorithm::Argon2d, Algorithm::Argon2i, Algorithm::Argon2id] {
            for ver in [Version::V0x10, Version::V0x13] {
                let params = Params::builder()
                    .memory(Memory::kib(u64::from(m)))
                    .passes(t)
                    .lanes(p)
                    .tag_len(TagLen::bytes(32))
                    .build()
                    .expect("grid params");

                let mut scalar_out = [0u8; 32];
                // SAFETY: `Backend::Scalar` is always available.
                unsafe {
                    hash_with_backend(
                        Backend::Scalar,
                        alg,
                        ver,
                        &params,
                        b"password",
                        b"somesalt",
                        b"key",
                        b"aad",
                        &mut scalar_out,
                    )
                }
                .expect("scalar hash");

                for &backend in &available {
                    if backend == Backend::Scalar {
                        continue;
                    }
                    let mut out = [0u8; 32];
                    // SAFETY: `backend` was filtered by `is_available()`.
                    unsafe {
                        hash_with_backend(
                            backend,
                            alg,
                            ver,
                            &params,
                            b"password",
                            b"somesalt",
                            b"key",
                            b"aad",
                            &mut out,
                        )
                    }
                    .expect("simd hash");
                    assert_eq!(
                        out, scalar_out,
                        "{backend} vs scalar for {alg:?} {ver:?} m={m} t={t} p={p}"
                    );
                }
            }
        }
    }
}

#[test]
fn blake2b_backends_agree_with_scalar() {
    assert!(detected_blake2b_backend().is_available());
    let inputs: &[&[u8]] = &[b"", b"abc", &[0x5Au8; 128], &[0xA5u8; 513]];
    for &input in inputs {
        let mut scalar_hash = [0u8; 64];
        // SAFETY: `Blake2bBackend::Scalar` is always available.
        unsafe { blake2b_with_backend(&mut scalar_hash, input, Blake2bBackend::Scalar) }
            .expect("scalar blake2b");

        let mut scalar_long = [0u8; 1024];
        // SAFETY: `Blake2bBackend::Scalar` is always available.
        unsafe { blake2b_long_with_backend(&mut scalar_long, input, Blake2bBackend::Scalar) }
            .expect("scalar blake2b_long");

        for &backend in Blake2bBackend::ALL {
            if !backend.is_available() {
                continue;
            }
            let mut got = [0u8; 64];
            // SAFETY: checked `backend.is_available()` immediately above.
            unsafe { blake2b_with_backend(&mut got, input, backend) }.expect("blake2b");
            assert_eq!(got, scalar_hash, "{backend} blake2b mismatch");

            let mut got_long = [0u8; 1024];
            // SAFETY: checked `backend.is_available()` immediately above.
            unsafe { blake2b_long_with_backend(&mut got_long, input, backend) }
                .expect("blake2b_long");
            assert_eq!(got_long, scalar_long, "{backend} blake2b_long mismatch");
        }
    }
}

#[test]
fn thread_count_does_not_affect_output_and_hasher_reuses_workspace() {
    let p_st = Params::builder()
        .memory(Memory::kib(256))
        .passes(2)
        .lanes(4)
        .threads(1)
        .tag_len(TagLen::bytes(32))
        .build()
        .expect("st params");
    let p_mt = Params::builder()
        .memory(Memory::kib(256))
        .passes(2)
        .lanes(4)
        .threads(4)
        .tag_len(TagLen::bytes(32))
        .build()
        .expect("mt params");

    let h_st = Argon2::new(Algorithm::Argon2id, Version::V0x13, p_st)
        .hash_with_ad(b"pass", b"12345678", b"sec", b"ad")
        .expect("st hash");
    let h_mt = Argon2::new(Algorithm::Argon2id, Version::V0x13, p_mt)
        .hash_with_ad(b"pass", b"12345678", b"sec", b"ad")
        .expect("mt hash");
    assert!(constant_time_eq(&h_st, &h_mt));

    let mut hasher = Argon2::new(Algorithm::Argon2id, Version::V0x13, p_mt).hasher();
    let mut out1 = [0u8; 32];
    let mut out2 = [0u8; 32];
    hasher
        .hash_into_with_ad(b"pass", b"12345678", b"sec", b"ad", &mut out1)
        .expect("reuse 1");
    hasher
        .hash_into_with_ad(b"pass", b"12345678", b"sec", b"ad", &mut out2)
        .expect("reuse 2");
    assert_eq!(out1.as_slice(), h_st.as_slice());
    assert_eq!(out1, out2);
    assert!(hasher.reserved_blocks() >= 256);
    hasher.clear();
    assert_eq!(hasher.reserved_blocks(), 0);
}

#[test]
fn extreme_memory_returns_allocation_error_without_aborting() {
    let params = Params::builder()
        .memory(Memory::kib(u64::from(u32::MAX)))
        .passes(1)
        .lanes(1)
        .tag_len(TagLen::bytes(32))
        .build()
        .expect("params build");
    let mut out = [0u8; 32];
    let err = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_into(b"pass", b"12345678", &mut out)
        .expect_err("4 TiB arena must fail cleanly");
    assert_eq!(err, Error::MemoryAllocationError);
}

#[test]
fn cancellable_derivation_aborts_single_and_multi_threaded() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    for &(lanes, threads) in &[(1u32, 1u32), (4, 4)] {
        let params = Params::builder()
            .memory(Memory::kib(4096))
            .passes(32)
            .lanes(lanes)
            .threads(threads)
            .tag_len(TagLen::bytes(32))
            .build()
            .expect("params");
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

        // Pre-set cancellation returns Ok(false) immediately without touching `out`.
        let preset = AtomicBool::new(true);
        let mut out = [0xAAu8; 32];
        assert_eq!(
            argon2.hash_into_with_ad_cancellable(b"pass", b"12345678", b"", b"", &mut out, &preset),
            Ok(false)
        );
        assert_eq!(out, [0xAAu8; 32]);

        // Mid-flight cancellation from another thread stops promptly and joins helpers cleanly.
        let flag = Arc::new(AtomicBool::new(false));
        let flag_bg = Arc::clone(&flag);
        let trigger = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(5));
            flag_bg.store(true, Ordering::Release);
        });
        let mut out_mid = [0u8; 32];
        let res = argon2.hash_into_with_ad_cancellable(
            b"pass",
            b"12345678",
            b"",
            b"",
            &mut out_mid,
            &flag,
        );
        let _ = trigger.join();
        assert!(matches!(res, Ok(false) | Ok(true)));
    }

    // Clearing the external AtomicBool after a transient pulse must never return Ok(true)
    // with a partial/corrupted tag: either it latches Ok(false) or produces the exact digest.
    let params = Params::builder()
        .memory(Memory::kib(1024))
        .passes(8)
        .lanes(4)
        .threads(4)
        .tag_len(TagLen::bytes(32))
        .build()
        .expect("params");
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let expected = argon2.hash(b"pass", b"12345678").expect("expected");
    for _ in 0..8 {
        let flag = Arc::new(AtomicBool::new(false));
        let pulse = Arc::clone(&flag);
        let t = std::thread::spawn(move || {
            for _ in 0..64 {
                pulse.store(true, Ordering::Release);
                std::thread::yield_now();
                pulse.store(false, Ordering::Release);
            }
        });
        let mut out = [0u8; 32];
        let completed = argon2
            .hash_into_with_ad_cancellable(b"pass", b"12345678", b"", b"", &mut out, &flag)
            .expect("cancellable hash");
        let _ = t.join();
        if completed {
            assert_eq!(out.as_slice(), expected.as_slice());
        }
    }
}
