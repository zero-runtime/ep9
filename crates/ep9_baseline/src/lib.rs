//! The baseline tier T1 (H38, `docs/adr/H38-baseline-tier-t1.md`; 04-execution section 4).
//!
//! Until the unlock row (H38 R7) this crate holds only the infra that starts before any tier
//! runs JS (H38 "Infra"; P09:37):
//!
//! | H38 item | Here | Runs JS? |
//! |---|---|---|
//! | I2 code space: chunk, write window, the D6 publish order, unwind registration | [`space`]: [`CodeSpace`] -> [`Reserved`] -> [`Closed`] -> [`Unwound`] -> [`Published`], [`PublishSink`] | no |
//! | I3 site tables (D4): builder and reader in the one note (11) form; the empty stack-map check | not here: `ep9_unit::sites` (form 1, the H24 and H35 fill of S3), the crate that a jitless loader links (route MC-w63-4). This crate gets the edge to it with the S4b translator | no |
//! | I4 stub runner: hand-written stubs through the encoder, `finalize_jit`, code memory, registry | `tests/stub_runner.rs` (the stubs live in the tests only, R7) | no |
//!
//! Rules (H38): no feature gate in this crate (R5; the finalizer call of A3 is the one
//! exception, and it is not here); no edge to the bytecode crate, no binary links this crate,
//! and no Baseline slot is installed outside the tests (R7). dep-guards checks 28-30 hold
//! them; check 5 keeps it out of the jitless ep9 (R6).
#![deny(unsafe_code)]
#![warn(missing_docs)]

// The one module with unsafe code: the unwind registration calls of `ep9_platform` and the
// `unsafe` constructors of `UnwindSpec` that carry their contract.
#[allow(unsafe_code)]
pub mod space;

pub use space::{
    Closed, CodeSpace, KIND_BASELINE, OBJECT_ALIGN, PublishSink, Published, Reserved, UnwindSpec,
    Unwound,
};
