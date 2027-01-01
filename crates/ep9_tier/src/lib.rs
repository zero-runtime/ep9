//! The T1 tier manager (H38, `docs/adr/H38-baseline-tier-t1.md`; the T1 S4 design, sections 3
//! and 12): the code between the `ep9_vm` tier hooks and the code memory. `ep9_vm` names no
//! type of this crate: its state lives in the isolate's opaque tier slot.
//!
//! ```text
//! TierHooks::on_hot(&mut TierCx, f, reason)        (the table: the S4b translator PR)
//!   Held::take(cx)                    the isolate's IsolateTier, out of its slot for the hook;
//!                                     made at the first compile: a chunk of the process code
//!                                     range, committed (CodeSpace owns it)
//!   held.reserve -> write -> register_unwind                  D6: write, close, unwind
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
//! | the per-isolate tier state (it owns the code chunks) | `IsolateTier`, `Held` | `jit` |
//! | which code ends when the code memory is full (H38-Q4) | `end` | `jit` |
//! | the publish into the VM | `publish`, `publish_form` (form T, the CALL car; through the crate-private `VmSink`) | `jit` |
//! | `exec_options`, `exec_options_for`, `TierFlags`, `report` (every build); the hook tables and `on_hot` (`t1`) | [`exec_options`], [`exec_options_for`], [`TierFlags`], [`report`]; `t1` | `jit` for `t1` |
//! | the process permit (doc 13 L-P): `Permit`, `set_permit`, `permit()` | [`Permit`], [`set_permit`], [`permit()`] | every build (`Permit::T1`: `jit` on a T1 target) |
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
// Which code ends when the code memory is full.
#[cfg(feature = "jit")]
mod end;

#[cfg(feature = "jit")]
pub use space::{
    Closed, CodeSpace, KIND_BASELINE, OBJECT_ALIGN, PublishSink, Published, Reserved, UnwindSpec,
    Unwound,
};
#[cfg(feature = "jit")]
pub use vm::{
    CHUNK_LEN, Counts, Held, ISOLATE_CODE_CAP, IsolateTier, PendingReserve, PublishError, publish,
    publish_form,
};

// The process permit (doc 13 L-P): every build.
mod permit;
pub use permit::{Permit, permit, set_permit};

// The T1 flags, `exec_options` and the counts: every build. The hook tables and the library
// `on_hot` (`t1`): the `jit` feature on a T1 target (the targets of `tests/t1_run.rs`).
mod exec;
pub use exec::{
    Report, TierFlags, calls_line, detail_lines, exec_options, exec_options_for, opt_counts,
    report, steps_line,
};
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[allow(unsafe_code)]
mod t1;
// For `tests/` only: the unwind info that the hooks give a text.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[doc(hidden)]
pub use t1::unwind_spec;
// 1 jump out of the code range for all T1 text: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[allow(unsafe_code)]
mod far;
// The choice of the sampled tier: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
mod choose;
// T2, the optimizer, over T1: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[allow(unsafe_code)]
mod t2;
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[doc(hidden)]
pub use t2::{OptTests, set_opt_tests};
// The facts of the VM in T1 text, for `ep9c` too: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
mod facts;
// The facts of the VM in T2 text, for `ep9c` too: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
mod t2_facts;
// The facts of the steps: the cfg of `t1`.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
mod steps;
