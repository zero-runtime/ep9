//! The T1 tier manager (H38, `docs/adr/H38-baseline-tier-t1.md`; the T1 S4 design, sections 3
//! and 12): the code between the `ep9_vm` tier hooks and the code memory. `ep9_vm` names no
//! type of this crate: its state lives in the isolate's opaque tier slot.
//!
//! ```text
//! TierHooks::on_hot(&mut TierCx, f, reason)        (the table: the S4b translator PR)
//!   Held::take(cx)                    the isolate's IsolateTier, out of its slot for the hook;
//!                                     made at the first compile: a chunk of the process code
//!                                     range, committed (CodeSpace owns it)
//!   held.space().reserve -> write -> register_unwind          D6: write, close, unwind
//!   publish(unwound, cx, f, name, profiler)                   D6 through VmSink:
//!     registry  TierCx::register      the last step that can refuse
//!     profiler  the closure           advisory (H38 D6 failure rule)
//!     slot      Registered::commit    last (R4)
//!   held.put_back(cx)
//! ```
//!
//! | Item | Here | Feature |
//! |---|---|---|
//! | H38 I2 code space, the D6 publish order, unwind registration | [`space`] (moved from `ep9_baseline`, seam S-1) | `jit` |
//! | the per-isolate tier state (it owns the code chunk) | `IsolateTier`, `Held` | `jit` |
//! | the publish into the VM | `publish`, `publish_form` (form T, the CALL car; through the crate-private `VmSink`) | `jit` |
//! | the `exec_options` builder (every build), the TierHooks table | not yet: with their callers and the translator | |
#![deny(unsafe_code)]
#![warn(missing_docs)]

// The modules with unsafe code: the unwind registration calls of `ep9_platform` and the
// `unsafe` constructors of `UnwindSpec` that carry their contract (`space`); the calls of the
// unsafe `TierCx::register` (`vm`).
#[cfg(feature = "jit")]
#[allow(unsafe_code)]
pub mod space;
#[cfg(feature = "jit")]
#[allow(unsafe_code)]
mod vm;

#[cfg(feature = "jit")]
pub use space::{
    Closed, CodeSpace, KIND_BASELINE, OBJECT_ALIGN, PublishSink, Published, Reserved, UnwindSpec,
    Unwound,
};
#[cfg(feature = "jit")]
pub use vm::{CHUNK_LEN, Counts, Held, IsolateTier, PublishError, publish, publish_form};
