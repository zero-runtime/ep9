//! Argon2d, Argon2i, and Argon2id key derivation (RFC 9106) with runtime-dispatched
//! SIMD compression and BLAKE2b backends.
//!
//! ```text
//!  fill_block   x86-64: AVX-512F -> AVX2 -> SSE2/SSSE3 -> scalar
//!               aarch64: NEON (with microarchitecture shootout on Linux) / scalar
//!               wasm32:  simd128 (compile-time) / scalar
//!  blake2b      x86/x86-64: AVX-512VL -> AVX2 -> SSE4.1 -> scalar
//!               other:      scalar
//!  memory       Linux >= 2 MiB: mmap(MAP_ANONYMOUS) + madvise(MADV_HUGEPAGE)
//!               other:          64-byte aligned alloc_zeroed + secure wipe on Drop
//!  parallel     non-wasm: single std::thread::scope + spin-barrier across 4*t sync points
//!               wasm:     single-threaded sequential fill
//! ```
//!
//! This module uses only `core` and `std` (no crate-external references), so it builds both
//! as part of `ep9_platform` and standalone for `wasm32-unknown-unknown` with `-simd128` and
//! `+simd128`.

pub mod error;
pub mod params;

mod blake2b;
mod block;
mod core;
mod fill_block;
mod memory;

pub use self::blake2b::{
    BLOCKBYTES as BLAKE2B_BLOCKBYTES, Blake2b, Blake2bBackend, OUTBYTES as BLAKE2B_OUTBYTES,
    blake2b, blake2b_backend, blake2b_long, blake2b_long_with_backend, blake2b_with_backend,
    detect_blake2b_backend,
};
pub use self::core::{Argon2, Hasher, constant_time_eq, hash_with_backend};
pub use self::error::Error;
pub use self::fill_block::{Backend, backend, detect};
pub use self::memory::{
    clear_internal_memory, clear_internal_memory_u64, physical_memory_bytes, secure_wipe,
    secure_wipe_u64,
};
pub use self::params::{
    Algorithm, Memory, Params, ParamsBuilder, TagLen, Version, validate_inputs,
};

/// The [`Backend`] this CPU resolved to, cached after the first call.
#[inline]
#[must_use]
pub fn detected_backend() -> Backend {
    self::fill_block::backend()
}

/// The BLAKE2b [`Blake2bBackend`] this CPU resolved to, cached after the first call.
#[inline]
#[must_use]
pub fn detected_blake2b_backend() -> Blake2bBackend {
    self::blake2b::blake2b_backend()
}
