//! Execution options (C-23; doc 13 §1.2, MODES-D7, MODES-D11; M5-P0 P0-VM5): the preset an
//! isolate runs and its type-feedback mode, given to [`Isolate::new_with`]. Also
//! [`build_info`], the features and the default preset of this build (MC-w17-5), which every
//! result JSON copies so a reading names the build it measured.
//!
//! ```text
//! ExecOptions::jit()      preset jit      feedback full       needs the `jit` feature (M-R6)
//! ExecOptions::jitless()  preset jitless  feedback ics_only   every build
//! ExecOptions::hybrid()   preset hybrid   feedback full       needs the `jit` feature too
//!   .feedback(Feedback::FULL | Feedback::ICS_ONLY)            the setter; works with each preset
//! Isolate::new(config)  =  Isolate::new_with(config, ExecOptions::default())
//! ExecOptions::default() = jit() with the `jit` feature, else jitless()
//! ```
//!
//! | Rule | Where |
//! |---|---|
//! | `IsolateConfig` is a Frozen H20 core line, so the options are a second argument, not a field (doc 13 §1.2) | [`Isolate::new_with`] |
//! | Opaque: no public field, so a later setter or preset is a new H20 golden line, never a changed one | [`ExecOptions`], [`Preset`], [`Feedback`] (associated consts) |
//! | A preset the build cannot run is an error, never a silent downgrade; it reuses `IsolateError::Config` (M-R6) | [`Isolate::new_with`] |
//! | The jitless preset defaults to `ics_only`; the jit and the hybrid preset to `full` (MODES-D11) | [`ExecOptions::jitless`], [`ExecOptions::jit`], [`ExecOptions::hybrid`] |
//!
//! M5-P0 stores the options (`Runtime::exec`). The feedback mode is in effect since M5-P3
//! (PROFILE6): `Isolate::new_with` picks the `ics_only` T0 handler table per `Cx`
//! (`Dispatch::table`), and `profile::records` reads the mode. `ics_only` keeps every IC and
//! every object-model input (allocation-site element-kind feedback included) and drops only
//! the `profile.rs` record hooks (MODES-D19).
//!
//! **Written once (M6-P0 SCHEMA6; MC-w21-8, MC-w22-13).** One place holds the mode:
//! `Runtime::exec`. [`install`] is its one writer, and `Isolate::new_with` calls it once,
//! before the isolate's first realm exists, so before any JS runs. Every reader takes the mode
//! from it through [`feedback_mode`] or [`records`]:
//!
//! ```text
//! Isolate::new_with ── install(rt, exec) ──> Runtime::exec   (a second write panics)
//!                                                │
//!       ┌──────────────────────┬────────────────┼───────────────────────────┐
//!   Cx::table (picked once,   profile::records   facts_export::keep        exec tests
//!   isolate.rs)               (the cold hooks)   (what an export keeps)
//! ```
//!
//! `window` has the table of `ics_only`, and its cold hooks ask the function too
//! (`tier::needs_records`).
//!
//! [`Isolate::new_with`]: crate::Isolate::new_with

/// An execution preset (doc 13 §1.2). Opaque: a new preset is a new associated const.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Preset(u8);

impl Preset {
    /// The JIT preset: runtime code generation allowed (needs the `jit` feature).
    pub const JIT: Preset = Preset(0);
    /// The jitless preset: no runtime code generation (every build).
    pub const JITLESS: Preset = Preset(1);
    /// The hybrid preset: a function of a unit starts in the native code of its unit, and the JIT takes over
    /// where there is none, where its guesses were wrong and where code comes at run time (needs the `jit`
    /// feature).
    pub const HYBRID: Preset = Preset(2);

    /// The preset name (`jit`, `jitless`, `hybrid`), as result JSON files write it. A value this build
    /// does not know (a later preset) is `unknown`, never a known name (MC-w18-3).
    pub const fn name(self) -> &'static str {
        match self.0 {
            0 => "jit",
            1 => "jitless",
            2 => "hybrid",
            _ => "unknown",
        }
    }

    /// The preset named `name` ([`Preset::name`]), if there is one.
    pub fn from_name(name: &str) -> Option<Preset> {
        match name {
            "jit" => Some(Preset::JIT),
            "jitless" => Some(Preset::JITLESS),
            "hybrid" => Some(Preset::HYBRID),
            _ => None,
        }
    }

    /// True if this build can run the preset: the jit and the hybrid preset need the `jit` feature (M-R6,
    /// doc 13:77); the jitless preset runs in every build (M-R3); a preset this build does not
    /// know runs in none (an allow-list, MC-w18-3).
    pub const fn available(self) -> bool {
        self.0 == Preset::JITLESS.0 || (self.makes_code() && cfg!(feature = "jit"))
    }

    /// True if an isolate with the preset can make code at run time: it takes tier hooks.
    pub(crate) const fn makes_code(self) -> bool {
        self.0 == Preset::JIT.0 || self.0 == Preset::HYBRID.0
    }

    /// True if an isolate with the preset runs the native code of units.
    pub const fn runs_unit_code(self) -> bool {
        self.0 == Preset::JITLESS.0 || self.0 == Preset::HYBRID.0
    }
}

/// The type-feedback mode (MODES-D11, MODES-D19). Opaque, as [`Preset`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Feedback(u8);

impl Feedback {
    /// T0 runs the `profile.rs` record hooks.
    pub const FULL: Feedback = Feedback(0);
    /// T0 keeps its ICs and every object-model input, and runs no `profile.rs` record hook.
    /// Stored from M5-P0; in effect since M5-P3 (PROFILE6: the second T0 handler table).
    pub const ICS_ONLY: Feedback = Feedback(1);
    /// For a sampled tier: T0 runs the handlers of `ICS_ONLY`, and its cold hooks record in a function only
    /// while the tier needs that: before a question at a power of 2, for 1 period if a direct one waits, and with
    /// code (`tier::needs_records`, `TierCx::waits_for_records`). It gives no profile (`abi::export_facts`).
    pub const WINDOW: Feedback = Feedback(2);

    /// The mode name (`full`, `ics_only`, `window`), as result JSON files write it. A value this
    /// build does not know is `unknown` (MC-w18-3).
    pub const fn name(self) -> &'static str {
        match self.0 {
            0 => "full",
            1 => "ics_only",
            2 => "window",
            _ => "unknown",
        }
    }

    /// The mode named `name` ([`Feedback::name`]), if there is one.
    pub fn from_name(name: &str) -> Option<Feedback> {
        match name {
            "full" => Some(Feedback::FULL),
            "ics_only" => Some(Feedback::ICS_ONLY),
            "window" => Some(Feedback::WINDOW),
            _ => None,
        }
    }
}

/// How an isolate executes (C-23): a preset, a type-feedback mode and the hook seats (fuzz,
/// tier). Opaque: made by a preset constructor, changed by setters, never by public fields. The
/// policy of doc 13 §1.2 (the `select()` install rank and accept list) is a private field that
/// only the preset constructors set (route MC-w24-3, M7-P4); the unit loader reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecOptions {
    preset: Preset,
    feedback: Feedback,
    fuzz: FuzzHooks,
    policy: Option<crate::select::Policy>,
    tier: crate::tier::TierSeat,
    far_jumps: Option<&'static crate::tier::FarJumps>,
    stable_facts: bool,
}

impl ExecOptions {
    /// The JIT preset with full feedback; `Isolate::new_with` refuses it without feature `jit`.
    pub const fn jit() -> ExecOptions {
        ExecOptions {
            preset: Preset::JIT,
            feedback: Feedback::FULL,
            policy: Some(crate::select::Policy::JIT),
            ..ExecOptions::jitless()
        }
    }

    /// The hybrid preset with full feedback; `Isolate::new_with` refuses it without feature `jit`. With no tier
    /// hooks a function that loses its unit code stays in T0, as each function of the jit preset does.
    pub const fn hybrid() -> ExecOptions {
        ExecOptions {
            preset: Preset::HYBRID,
            policy: Some(crate::select::Policy::HYBRID),
            ..ExecOptions::jit()
        }
    }

    /// The jitless preset with `ics_only` feedback (its default, MODES-D11).
    pub const fn jitless() -> ExecOptions {
        ExecOptions {
            preset: Preset::JITLESS,
            feedback: Feedback::ICS_ONLY,
            fuzz: FuzzHooks::NONE,
            policy: Some(crate::select::Policy::JITLESS),
            tier: crate::tier::TierSeat::NONE,
            far_jumps: None,
            stable_facts: false,
        }
    }

    /// The default options of this build: [`ExecOptions::jit`] with the `jit` feature, else
    /// [`ExecOptions::jitless`]. [`Isolate::new`](crate::Isolate::new) uses them.
    pub const fn build_default() -> ExecOptions {
        if cfg!(feature = "jit") {
            ExecOptions::jit()
        } else {
            ExecOptions::jitless()
        }
    }

    /// The same options with the feedback mode `f` (each preset takes each mode).
    #[must_use]
    pub const fn feedback(self, f: Feedback) -> ExecOptions {
        ExecOptions {
            feedback: f,
            ..self
        }
    }

    /// The same options for a run that writes its facts (`--facts-out` of `ep9`).
    /// The garbage collector changes nothing in them, so the same program with the same input gives the same
    /// facts, but for what depends on the clock:
    ///
    /// ```text
    ///              other runs                                       this one
    ///  a shape     goes with its last object, and the next object   stays, so a site keeps its case and gets no
    ///              gets a new one                                   second one for the same shape
    ///  a poll      comes sooner before a collection                 after a full budget
    ///  the sweep   on a thread of its own: the next collection      on the thread of the program, for the whole
    ///              depends on its speed                             process
    /// ```
    #[must_use]
    pub const fn stable_facts(self) -> ExecOptions {
        ExecOptions {
            stable_facts: true,
            ..self
        }
    }

    /// True after [`ExecOptions::stable_facts`].
    pub(crate) const fn has_stable_facts(&self) -> bool {
        self.stable_facts
    }

    /// The preset.
    pub const fn preset(&self) -> Preset {
        self.preset
    }

    /// The feedback mode.
    pub const fn feedback_mode(&self) -> Feedback {
        self.feedback
    }

    /// The `select()` policy of the preset (doc 13 §1.2: the install rank and the accept
    /// list), as the preset constructor set it; `None` for a preset with no policy in this
    /// build.
    pub(crate) const fn policy(&self) -> Option<crate::select::Policy> {
        self.policy
    }

    /// The same options with the tier hooks `hooks` and the start `start` (T1 stage S4a; the
    /// seat recipe of `FuzzHooks`: a private `Copy` field, equal by the table's address and
    /// the start). The jit and the hybrid preset take them: [`Isolate::new_with`] refuses a jitless
    /// isolate with hooks (a jitless build installs none, doc 13 §3.4). With
    /// `TierStart::FirstEntry` the isolate's feedback threshold is 0, whatever
    /// `IsolateConfig::feedback_threshold` says.
    ///
    /// [`Isolate::new_with`]: crate::Isolate::new_with
    /// `TierHooks` and `TierStart` are in the `tier` module, which the public doc hides.
    #[must_use]
    pub const fn tier_hooks(
        self,
        hooks: &'static crate::tier::TierHooks,
        start: crate::tier::TierStart,
    ) -> ExecOptions {
        ExecOptions {
            tier: crate::tier::TierSeat::new(hooks, start),
            ..self
        }
    }

    /// The same options for a table that makes a second code for a function: a function with code is sampled
    /// too, so [`TierHooks::on_hot`](crate::tier::TierHooks::on_hot) gets it.
    #[must_use]
    pub const fn sample_code(self) -> ExecOptions {
        ExecOptions {
            tier: self.tier.higher(),
            ..self
        }
    }

    /// True after [`ExecOptions::sample_code`].
    pub(crate) const fn tier_higher(&self) -> bool {
        self.tier.is_higher()
    }

    /// The same options with `jumps`: the table calls and the exits of T1 text go through them, not to the
    /// program text at once.
    #[must_use]
    pub const fn far_jumps(self, jumps: Option<&'static crate::tier::FarJumps>) -> ExecOptions {
        ExecOptions {
            far_jumps: jumps,
            ..self
        }
    }

    /// The value of [`ExecOptions::far_jumps`].
    pub(crate) const fn jumps(&self) -> Option<&'static crate::tier::FarJumps> {
        self.far_jumps
    }

    /// The tier hook table of these options, if one is set (the one null test of a sample).
    #[inline(always)]
    pub(crate) const fn tier_table(&self) -> Option<&'static crate::tier::TierHooks> {
        self.tier.table()
    }

    /// The tier start of these options ([`crate::tier::TierStart::Sampled`] with no table).
    pub(crate) const fn tier_start(&self) -> crate::tier::TierStart {
        self.tier.start()
    }

    /// The feedback threshold of an isolate with these options whose `IsolateConfig` says
    /// `configured`: 0 under [`crate::tier::TierStart::FirstEntry`] and
    /// [`crate::tier::TierStart::EachUnit`] (each function gets its vector at its first call, S4 design
    /// §10), else `configured`.
    pub(crate) const fn feedback_threshold(&self, configured: u32) -> u32 {
        use crate::tier::TierStart::{EachUnit, FirstEntry};
        match (self.tier_table(), self.tier_start()) {
            (Some(_), FirstEntry | EachUnit) => 0,
            _ => configured,
        }
    }

    /// True under [`crate::tier::TierStart::EachUnit`]: each budget unit polls.
    pub(crate) const fn polls_each_unit(&self) -> bool {
        self.tier_table().is_some() && matches!(self.tier_start(), crate::tier::TierStart::EachUnit)
    }
}

impl Default for ExecOptions {
    fn default() -> Self {
        ExecOptions::build_default()
    }
}

/// Stores `exec` as the execution options of the isolate of `rt` (the module docs): once,
/// before its first realm exists, so before any JS runs. `Isolate::new_with` is the one
/// caller. A second write panics in every build (it costs one load per isolate): it would
/// leave `Cx::table`, picked from the first mode, and the cold hooks, which read the second,
/// on two modes (MC-w21-8). The test is the realm key: the first realm makes it, and no later
/// realm or JS clears it. Tier hooks with the jitless preset are an error, never a silent
/// drop (M-R6): a jitless isolate installs no tier hooks (doc 13 §3.4). `threshold` is
/// `IsolateConfig::feedback_threshold`.
pub(crate) fn install(
    rt: &crate::runtime::Runtime,
    exec: ExecOptions,
    threshold: u32,
) -> Result<(), &'static str> {
    assert!(
        rt.root(crate::runtime::Root::RealmKey) == crate::frame::UNDEFINED,
        "the execution options of an isolate are written once, before its first realm \
         (MC-w21-8)"
    );
    if exec.tier_table().is_some() && !exec.preset().makes_code() {
        return Err(
            "tier hooks need the jit preset or the hybrid one: a jitless isolate installs none",
        );
    }
    if exec.feedback_mode() == Feedback::WINDOW && !crate::tier::samples(&exec) {
        return Err("the feedback mode window needs tier hooks with a sampled start");
    }
    rt.exec.set(exec);
    crate::regexp::arm_native(rt, &exec);
    if exec.feedback_threshold(threshold) == 0 {
        crate::regexp::fuse_at_once(rt);
    }
    Ok(())
}

/// The feedback mode of the isolate of `rt`: what [`install`] stored.
#[inline(always)]
pub(crate) fn feedback_mode(rt: &crate::runtime::Runtime) -> Feedback {
    rt.exec.get().feedback_mode()
}

/// True if the isolate of `rt` runs the `profile.rs` record hooks: its feedback mode is not
/// `ics_only` (MODES-D11). The test of `facts_export::keep` (what an export keeps) and of the count of
/// the loop polls. The other hooks ask `profile::records_at` (the same for `full` and `ics_only`; MC-w22-13).
#[inline(always)]
pub(crate) fn records(rt: &crate::runtime::Runtime) -> bool {
    feedback_mode(rt) != Feedback::ICS_ONLY
}

/// What this build of ep9_vm is (MC-w17-5): its features and the preset of
/// [`ExecOptions::default`]. Result JSON files write both (test262, bench).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    /// The ep9_vm features on in this build, out of `jit`, `become`, `spike-native`,
    /// `ic-stats`, `rx1` (only when RX1 is the RegExp backend) and `rx0`, in that order.
    pub features: &'static [&'static str],
    /// The name of the default preset ([`Preset::name`]).
    pub preset: &'static str,
}

/// The features on in this build (the order of [`BuildInfo::features`]).
const FEATURES: &[&str] = &[
    #[cfg(feature = "jit")]
    "jit",
    #[cfg(feature = "become")]
    "become",
    #[cfg(feature = "spike-native")]
    "spike-native",
    #[cfg(feature = "ic-stats")]
    "ic-stats",
    // RX1 as the RegExp backend (H27: `rx1` on and `rx0` off), so a run record (test262
    // `--json`, `ep9 --version`) tells the RX0 and RX1 builds apart.
    #[cfg(all(feature = "rx1", not(feature = "rx0")))]
    "rx1",
    // The RX0 override of the differential checks; never in an ep9 build (H27).
    #[cfg(feature = "rx0")]
    "rx0",
];

/// The [`BuildInfo`] of this build.
pub fn build_info() -> BuildInfo {
    BuildInfo {
        features: FEATURES,
        preset: ExecOptions::build_default().preset().name(),
    }
}

/// `features jit,become; preset jit` (`features none` when no feature is on): the second line
/// of `ep9 --version`.
impl std::fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let features = if self.features.is_empty() {
            "none".to_string()
        } else {
            self.features.join(",")
        };
        write!(f, "features {features}; preset {}", self.preset)
    }
}

/// The fuzz-hook seat of an isolate (M5-P1 REPRL2; w16 O7, V10-D27): the place in
/// [`ExecOptions`] where the hooks that a fuzzer host sets for one isolate live.
///
/// ```text
/// REPRL child, per script:  ExecOptions (preset, feedback, fuzz hooks) -> Isolate::new_with
///                                                                         -> Runtime::exec
///                           the isolate drops at the end of the script: its hooks go with it
/// ```
///
/// Why a seat in the options: V8 once leaked a fuzz flag from one REPRL script to the next
/// through a process global (V8 ac1bee768f, MODES-CHECK-w16 O7). ep9 runs one fresh isolate per
/// REPRL script, so a hook stored here cannot reach the next script; a static or a
/// thread-local could (ep9 has per-thread state that outlives an isolate).
///
/// Empty in M5-P1: each hook comes with its feature (fuse pop after FR0 and CONST/REP;
/// tier-up and deopt with T1; PIN), never before (V10-D27). How a hook is added:
/// - a private field here, `Copy` data (the options sit in a `Cell` in the isolate's
///   `Runtime`; no captured state, so per-run state stays in the isolate): a `&'static` table
///   of `fn` pointers with its own `PartialEq` (by address of the table), not a bare `fn`
///   pointer, because `derive(PartialEq)` over a fn-pointer field fails under `-D warnings`
///   (`unpredictable_function_pointer_comparisons`; MODES-CHECK-w18 MC-w18-8);
/// - a setter on [`ExecOptions`] (a new H20 golden line, `embed (not core)`; never a public
///   field), and its reader through `rt.exec.get().fuzz_hooks()`;
/// - a `None` default, so a build or an embedder that sets no hook runs as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FuzzHooks {}

impl FuzzHooks {
    /// No hook set: every preset constructor starts with it.
    pub(crate) const NONE: FuzzHooks = FuzzHooks {};
}

impl ExecOptions {
    /// The fuzz hooks of these options (the seat; none is built yet, V10-D27).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the seat: the first fuzz hook reads it (V10-D27)")
    )]
    pub(crate) const fn fuzz_hooks(&self) -> FuzzHooks {
        self.fuzz
    }
}

#[cfg(test)]
mod fuzz_seat_tests {
    //! The fuzz-hook seat (M5-P1 REPRL2): every preset starts empty, the feedback setter keeps
    //! it, and each isolate reads its own copy (the one `Isolate::new_with` stored).

    use super::{ExecOptions, Feedback, FuzzHooks};
    use crate::{Isolate, IsolateConfig};

    #[test]
    fn every_preset_starts_with_an_empty_seat() {
        for o in [
            ExecOptions::jit(),
            ExecOptions::jitless(),
            ExecOptions::hybrid(),
            ExecOptions::build_default(),
            ExecOptions::default(),
            ExecOptions::jitless().feedback(Feedback::FULL),
        ] {
            assert_eq!(o.fuzz_hooks(), FuzzHooks::NONE, "{o:?}");
        }
        assert_eq!(FuzzHooks::default(), FuzzHooks::NONE);
    }

    #[test]
    fn each_isolate_holds_its_own_options() {
        let a = Isolate::new_with(IsolateConfig::default(), ExecOptions::jitless()).unwrap();
        let b = Isolate::new_with(
            IsolateConfig::default(),
            ExecOptions::jitless().feedback(Feedback::FULL),
        )
        .unwrap();
        assert_eq!(a.rt.exec.get().feedback_mode(), Feedback::ICS_ONLY);
        assert_eq!(b.rt.exec.get().feedback_mode(), Feedback::FULL);
        assert_eq!(a.rt.exec.get().fuzz_hooks(), FuzzHooks::NONE);
        drop(a);
        let c = Isolate::new(IsolateConfig::default()).unwrap();
        assert_eq!(c.rt.exec.get(), ExecOptions::default());
        assert_eq!(b.rt.exec.get().fuzz_hooks(), FuzzHooks::NONE);
    }
}

#[cfg(test)]
mod tests {
    use super::{ExecOptions, Feedback, Preset};
    use crate::{Isolate, IsolateConfig, IsolateError};

    /// MC-w18-3: the names and `available` are an allow-list. A value no build assigns (255,
    /// at the top of the range, never the next planned one) is `unknown`, no build runs it,
    /// and `new_with` refuses it with a text that is not the jit one.
    #[test]
    fn an_unknown_preset_or_mode_is_refused() {
        let (p, f) = (Preset(255), Feedback(255));
        assert_eq!((p.name(), f.name()), ("unknown", "unknown"));
        assert!(!p.available());
        assert_eq!(Preset::from_name(p.name()), None);
        assert_eq!(Feedback::from_name(f.name()), None);
        let exec = ExecOptions {
            preset: p,
            ..ExecOptions::jitless()
        };
        match Isolate::new_with(IsolateConfig::default(), exec) {
            Err(IsolateError::Config(m)) => {
                assert!(
                    m.contains("unknown preset") && !m.contains("jit feature"),
                    "{m}"
                )
            }
            Err(e) => panic!("another error: {e}"),
            Ok(_) => panic!("an unknown preset ran"),
        }
    }
}
