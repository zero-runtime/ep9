//! The SIMD bodies of ep9_url against their scalar twins (R38 sections 5.2 and 9.5; phase
//! U5b; ep9's own rule, ada has no such fuzzer). Every body of every SIMD table that this CPU
//! and build can run (url-tabs, url-delim, url-scan, url-pct; the run-time test of each
//! feature, as the pick does) gives the answer of its scalar twin, exactly: the index, the
//! flags, the bytes. The compare is the one of the crate's twin tests
//! (`crates/ep9_url/src/simd/mod.rs`), through the `cfg(fuzzing)` hook `simd::fuzz_twin`. Not
//! in FUZZ_SMOKE and not in the fuzz.yml matrix: CI builds it and replays its seeds
//! (`-runs=0`); its mutation runs are month-end only (R38 section 9.5).
//!
//! ```text
//! input: bytes 0-1 = the start (u16 LE, taken mod the length of the rest + 1), then the bytes
//!   to scan (at most 8,192)
//! checks: for each table and each body this host can run, each function of the table on
//!   (bytes, start) = its scalar twin
//! crash = a panic or an abort anywhere, or a body whose answer differs (the message names the
//!   table, the body and the function)
//! ```
//!
//! The same compares run in the crate's tests (twin parts 1-3), so a false report shows there
//! first.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// The longest scan input: the bodies step 16 and 32 bytes, so a long input adds no new path.
const MAX_LEN: usize = 8192;

fuzz_target!(|data: &[u8]| {
    let Some((start, rest)) = data.split_first_chunk::<2>() else {
        return;
    };
    let rest = &rest[..rest.len().min(MAX_LEN)];
    let start = usize::from(u16::from_le_bytes(*start)) % (rest.len() + 1);
    if let Err(why) = ep9_url::simd::fuzz_twin(rest, start) {
        panic!("a SIMD body differs from its scalar twin: {why}");
    }
});
