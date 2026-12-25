//! The block functions of the hash functions that a host needs beside SHA-256 (`node:crypto` of
//! `ep9_rt`, which names no crate of the platform; H40 rule A-2): the picks of
//! `ep9_platform::digest` for this processor. SHA-256 has its slot in `ep9_bytecode::sha256`.

pub use ep9_platform::digest::{Sha1Blocks, Sha512Blocks, sha1_blocks, sha512_blocks};
