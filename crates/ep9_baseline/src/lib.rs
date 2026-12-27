//! The baseline tier T1 translator (H38, `docs/adr/H38-baseline-tier-t1.md`; 04-execution
//! section 4; the T1 S4 design `docs/plan/notes/t1-s4-design.md`, sections 4, 5, 8 and 12).
//!
//! The translator takes a [`CompileRequest`] (plain data: bytecode, counts, handler table,
//! target, control form, data register form, count flag, the VM layout facts, test controls)
//! and gives a [`Translation`] (a `CodeDesc` of `ep9_masm`, the site table, the table calls,
//! the unwind rows, the static class counts) or a [`Refusal`]. It makes no code-space call and
//! no finalizer call: the caller finalizes and places the code (`ep9_tier` for JIT code, the
//! build tool for unit text). The same text serves both finalizers: every external reference
//! is a load through the isolate register (K4: `[x28 + CX_RT_INLINE + 8i]`).
//!
//! | Module | What |
//! |---|---|
//! | [`request`] | the request, the VM layout facts, the refusal causes (section 12, seam S-1) |
//! | [`classes`] | the class of each opcode, a `match` with no wildcard (section 4, rule T-1) |
//! | [`ops`] | the portable op set, one trait, aarch64 and x86-64 forms (section 8) |
//! | `templates` | the class I, F, S templates and the seams of form N (sections 4, 5) |
//! | [`translate`](mod@translate) | the translator |
//!
//! | H38 item | Home |
//! |---|---|
//! | I2 code space: chunk, write window, the D6 publish order, unwind registration | `ep9_tier::space` (T1 PR 3, seam S-1) |
//! | I3 site tables (D4) | `ep9_unit::sites`, the crate that a jitless loader links (route MC-w63-4) |
//! | I4 stub runner | the `tests/stub_runner.rs` of `ep9_tier` |
//!
//! Rules (H38): no feature gate in this crate (R5; the finalizer call of A3 is the one
//! exception, and it is not here). The R7 lock ended with DL row T1-UNLOCK: this crate reads
//! bytecode, and `ep9_tier` is its one dependent. dep-guards checks 28-30 hold the edges;
//! check 5 keeps it out of the jitless ep9 (R6).
#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod classes;
pub mod ops;
pub mod request;
mod templates;
pub mod translate;

pub use classes::{Class, Family, GENERATOR_LIST_MAX, Miss, Seam, class_of};
pub use request::{
    AccessFacts, Arch, CallFrameFacts, CallSiteFacts, CompileRequest, ConstructFacts, Control,
    DataReg, GeneratorFacts, HeapFacts, IcFacts, InstanceFacts, LengthFacts, ModuleFacts,
    NumberFacts, ProtoFacts, Refusal, RepSets, RtEntries, SharedFacts, StoreFacts, StringFacts,
    StubFacts, TestControls, ValueBits, VmLayout,
};
pub use translate::{CallSite, OFF_IN_REGISTER, Share, TextClass, Translation, translate};
