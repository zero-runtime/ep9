//! The baseline tier T1 translator (H38, `docs/adr/H38-baseline-tier-t1.md`; 04-execution
//! section 4; the T1 S4 design, section 12, seam S-1).
//!
//! The translator takes a compile request (plain data: bytecode, counts, handler table, slot
//! count, target, control form) and gives a `CodeDesc` of `ep9_masm`, or a refusal. It makes
//! no code-space call and no finalizer call: the caller finalizes and places the code
//! (`ep9_tier` for JIT code, the build tool for unit text). The translator comes with the S4b
//! translator PR; until then this crate is empty.
//!
//! | H38 item | Home |
//! |---|---|
//! | I2 code space: chunk, write window, the D6 publish order, unwind registration | `ep9_tier::space` (moved there from this crate by T1 PR 3, seam S-1) |
//! | I3 site tables (D4) | `ep9_unit::sites`, the crate that a jitless loader links (route MC-w63-4) |
//! | I4 stub runner | the `tests/stub_runner.rs` of `ep9_tier` |
//!
//! Rules (H38): no feature gate in this crate (R5; the finalizer call of A3 is the one
//! exception, and it is not here); no edge to the bytecode crate, no binary links this crate,
//! and no Baseline slot is installed outside the tests (R7). dep-guards checks 28-30 hold
//! them; check 5 keeps it out of the jitless ep9 (R6).
#![deny(unsafe_code)]
#![warn(missing_docs)]
