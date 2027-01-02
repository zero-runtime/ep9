//! The T1 flags of a binary and the [`ExecOptions`] they give (the T1 S4 design, sections 10
//! and 12; H38 D8): the one builder [`exec_options_for`], and [`exec_options`] for the default
//! dispatch, in every build. Also the T1 counts of the process ([`report`]).
//!
//! ```text
//! exec_options(preset, flags)       =  exec_options_for(preset, flags, Dispatch::DEFAULT)
//! exec_options_for(preset, flags, dispatch)
//!                                      reads the process permit (the first read fixes it)
//!   flags OFF                       -> ExecOptions::jit() / hybrid() / jitless()  (the preset's own; no hooks)
//!   T1 flag, no T1 in this build    -> Err (the jit feature is off, or the target has no T1)
//!   T1 flag, the permit has no T1   -> Err (doc 13 L-P; set_permit before the first isolate)
//!   T1 flag, preset jitless         -> Err (M-R6: never a silent drop)
//!   --tier=baseline   (t1)          -> .tier_hooks(SAMPLED or SAMPLED_T, TierStart::Sampled)
//!                                      .feedback(WINDOW): T0 records only what the tier needs
//!                                      (a host that wants the profile of the run sets FULL)
//!   --force-tier=baseline (force)   -> .tier_hooks(FORCED or FORCED_T, TierStart::FirstEntry)
//!                                      (the _T tables: form T code, for a threaded dispatch)
//!   --tier=opt        (t1, opt)     -> the tables of crate::t2, as --tier=baseline, and a function with
//!                                      T1 code is sampled too (ExecOptions::sample_code)
//!   --force-tier=opt  (force, opt)  -> the tables of crate::t2, TierStart::EachUnit: T0 -> T2
//! ```
//!
//! | Rule | Where |
//! |---|---|
//! | The code form follows the dispatch of the isolate, which the host passes: give the same dispatch to `IsolateConfig` | [`exec_options_for`] |
//! | Default OFF: with no flag the options are the preset's own, as before this crate had a caller | [`exec_options`] |
//! | A flag the build or the preset cannot run is an error (M-R6; `ep9_vm` `exec::install` uses the same error type) | [`exec_options`] |
//! | Every call reads the process permit, so the first isolate's options fix it (doc 13 L-P; a later `set_permit` is refused) | [`exec_options`], [`permit()`](fn@crate::permit) |
//! | The counts are process totals (every isolate of the process adds to them); `ep9` runs 1 isolate | [`report`] |
//! | The report is a diagnostic: no public output format (the T1 S4 design, section 10) | [`Report`]'s `Display` |

use core::sync::atomic::{AtomicU64, Ordering};

use ep9_vm::{Dispatch, ExecOptions, Preset};

/// The T1 flags of a binary (`ep9 --tier=baseline`, `ep9 --force-tier=baseline`). Both off is
/// the default: no tier hooks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TierFlags {
    /// `--tier=baseline`: the hooks with `TierStart::Sampled`; a function compiles at a budget
    /// poll after it got its vector (H38 D8).
    pub t1: bool,
    /// `--force-tier=baseline`: the hooks with `TierStart::FirstEntry`; each function gets its
    /// vector at its first call and compiles then (the T1 S4 design, section 10).
    pub force: bool,
    /// `--tier=opt` (with `t1`) and `--force-tier=opt` (with `force`): T2 too (`crate::t2`). With `force`
    /// each function goes from T0 to T2, with no T1 between them. Alone it does nothing.
    pub opt: bool,
}

impl TierFlags {
    /// No T1 flag: no hooks.
    pub const OFF: TierFlags = TierFlags {
        t1: false,
        force: false,
        opt: false,
    };

    /// True if a T1 flag is on.
    pub const fn on(self) -> bool {
        self.t1 || self.force
    }
}

/// The execution options of the preset `preset` with the T1 flags `flags` (the module docs).
/// With no flag: the preset's own options ([`ExecOptions::jit`], [`ExecOptions::hybrid`],
/// [`ExecOptions::jitless`]), so `exec_options(ExecOptions::default().preset(), TierFlags::OFF)`
/// is `ExecOptions::default()`. With `force` and `t1` both on, `force` wins.
///
/// The isolate has the default dispatch ([`Dispatch::DEFAULT`]); a host that sets another one in
/// its `IsolateConfig` calls [`exec_options_for`].
///
/// Every call reads the process permit ([`permit()`](fn@crate::permit)), so the first call
/// fixes it (doc 13 L-P).
///
/// # Errors
/// A T1 flag in a build with no T1 (the `jit` feature is off, or the target has no T1 code
/// generator), with a process permit that has no T1, or with the `jitless` preset. The
/// order is build, permit, preset (doc 13 L-A, L-P, L-B), so a jitless binary names its build.
pub fn exec_options(preset: Preset, flags: TierFlags) -> Result<ExecOptions, &'static str> {
    exec_options_for(preset, flags, Dispatch::DEFAULT)
}

/// [`exec_options`] for an isolate with the dispatch `dispatch` (its `IsolateConfig::dispatch`).
/// The T1 code form follows it: form T (a JS call is a frame push and a jump) under a threaded
/// dispatch, else form N (a JS call nests a native frame). Another dispatch in the
/// isolate than here is safe: form T code never runs under the match loop (T0 runs), and form N
/// code runs under every dispatch.
///
/// # Errors
/// As [`exec_options`].
pub fn exec_options_for(
    preset: Preset,
    flags: TierFlags,
    dispatch: Dispatch,
) -> Result<ExecOptions, &'static str> {
    let permit = crate::permit::permit();
    let base = match preset {
        Preset::JIT => ExecOptions::jit(),
        Preset::HYBRID => ExecOptions::hybrid(),
        _ => ExecOptions::jitless(),
    };
    if !flags.on() {
        return Ok(base);
    }
    with_hooks(base, flags, dispatch, permit)
}

/// `base` with the T1 hook table of `crate::t1` for the dispatch `dispatch`; with T1 in the
/// process permit `permit` and the jit preset only.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
fn with_hooks(
    base: ExecOptions,
    flags: TierFlags,
    dispatch: Dispatch,
    permit: crate::permit::Permit,
) -> Result<ExecOptions, &'static str> {
    use ep9_vm::{Feedback, tier::TierStart};
    if !permit.allows_t1() {
        return Err(
            "T1 is not in the process permit (ep9_tier::set_permit before the first isolate)",
        );
    }
    if base.preset() == Preset::JITLESS {
        return Err("T1 needs the jit or the hybrid preset");
    }
    let force = flags.force;
    let control = crate::t1::control_for(dispatch);
    let base = base.far_jumps(crate::far::jumps());
    if flags.opt {
        if !permit.allows_t2() {
            return Err("T2 is not in the process permit (ep9_tier::set_permit)");
        }
        let hooks = crate::t2::hooks(force, control);
        return Ok(if force && base.preset() == Preset::HYBRID {
            // T2 takes a function from the baseline code of its unit.
            base.tier_hooks(hooks, TierStart::EachUnit).sample_code()
        } else if force {
            base.tier_hooks(hooks, TierStart::EachUnit)
        } else {
            (base.tier_hooks(hooks, TierStart::Sampled))
                .feedback(Feedback::WINDOW)
                .sample_code()
        });
    }
    let hooks = crate::t1::hooks(force, control);
    Ok(if force {
        base.tier_hooks(hooks, TierStart::FirstEntry)
    } else {
        base.tier_hooks(hooks, TierStart::Sampled)
            .feedback(Feedback::WINDOW)
    })
}

/// No T1 in this build.
#[cfg(not(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
)))]
fn with_hooks(
    _: ExecOptions,
    _: TierFlags,
    _: Dispatch,
    _: crate::permit::Permit,
) -> Result<ExecOptions, &'static str> {
    // The permit has the cfg of this function (doc 13 M-R2): its BUILD allows no T1 here.
    // With the assert of `crate::t1`, another cfg on its `HAS_T1` is a build error.
    const _: () = assert!(!crate::permit::Permit::BUILD.allows_t1());
    Err("T1 is not in this build (the jit feature is off, or this target has no T1)")
}

/// The number of refusal causes: 0 to 63 (`ep9_vm` `tier::CAUSE_MAX` is 63).
pub(crate) const CAUSES: usize = 64;

/// The functions that got T1 code (the publish reached the slot write), in this process.
pub(crate) static COMPILED: AtomicU64 = AtomicU64::new(0);
/// The bytes of the published T1 text, in this process.
pub(crate) static TEXT: AtomicU64 = AtomicU64::new(0);
/// The refused functions by cause (`TierCx::refuse`), in this process.
pub(crate) static REFUSED: [AtomicU64; CAUSES] = [const { AtomicU64::new(0) }; CAUSES];

/// The T1 counts of the process (the first table of the T1 S4 design, section 10, with no
/// "entered" column: the VM has no counter for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// The functions that got T1 code.
    pub compiled: u64,
    /// The refused functions, by cause (index = the cause: 1 to 7 the translator's
    /// `Refusal::cause`, 8 to 13 the tier manager's (13: no T1 in the process permit)).
    pub refused: [u64; CAUSES],
    /// The bytes of the published T1 text (the machine code of the `compiled` functions; the
    /// padding between 2 functions is not in it).
    pub text: u64,
}

impl Report {
    /// The refused functions of every cause.
    pub fn refused_total(&self) -> u64 {
        self.refused.iter().sum()
    }
}

impl core::fmt::Display for Report {
    /// `t1 compiled=N refused=M causes=c:n,c:n text=B` (each cause with a count, in cause order),
    /// or `causes=-` with no refusal.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "t1 compiled={} refused={} causes=",
            self.compiled,
            self.refused_total()
        )?;
        let mut any = false;
        for (cause, &n) in self.refused.iter().enumerate() {
            if n > 0 {
                write!(f, "{}{cause}:{n}", if any { "," } else { "" })?;
                any = true;
            }
        }
        if !any {
            f.write_str("-")?;
        }
        write!(f, " text={}", self.text)
    }
}

/// The steps and calls of T1 code by opcode byte (`ep9_vm::tier::step_counts`): the opcodes
/// that T1 text does not run inline, the most steps first. `None` with no count: every build
/// without the `ep9_vm` feature `tier-stats`.
pub fn steps_line() -> Option<String> {
    steps_text(&ep9_vm::tier::step_counts())
}

/// `t1 steps BYTE:N,BYTE:N`, the largest count first (equal counts in byte order).
fn steps_text(counts: &[u64; 256]) -> Option<String> {
    let mut rows: Vec<(usize, u64)> = (0..).zip(counts.iter().copied()).collect();
    rows.retain(|r| r.1 > 0);
    rows.sort_by_key(|r| core::cmp::Reverse(r.1));
    let rows: Vec<String> = rows.iter().map(|(b, n)| format!("{b}:{n}")).collect();
    (!rows.is_empty()).then(|| format!("t1 steps {}", rows.join(",")))
}

/// The text classes of `ep9_baseline::TextClass`, in order.
const TEXT_CLASSES: [&str; 9] = [
    "load", "store", "number", "context", "truth", "step", "call", "keyed", "other",
];
/// Of each text class of the functions that T1 translated, also of those that it could not
/// place: the instructions, then the text bytes in their order, in the miss blocks and in the
/// other cold blocks. In this process.
pub(crate) static TEXT_BY_CLASS: [[AtomicU64; 4]; TEXT_CLASSES.len()] =
    [const { [const { AtomicU64::new(0) }; 4] }; TEXT_CLASSES.len()];
/// The text bytes that found no room in a code space, in this process.
pub(crate) static REFUSED_TEXT: AtomicU64 = AtomicU64::new(0);
/// The text bytes of the largest function that T1 translated, in this process.
pub(crate) static LARGEST_TEXT: AtomicU64 = AtomicU64::new(0);

/// The loop entries in the published T1 text, in this process.
pub(crate) static LOOPS: AtomicU64 = AtomicU64::new(0);
/// The frames of T0 that went on in T1 text at a loop header, in this process.
pub(crate) static ENTERED: AtomicU64 = AtomicU64::new(0);

/// The counts of T2 in this process (`crate::t2`).
#[derive(Debug)]
pub(crate) struct Opt {
    /// The codes that were published, their text bytes, their bytes of bytecode, and the time of all compiles
    /// in nanoseconds.
    pub made: [AtomicU64; 4],
    /// The compiles with no code, by cause (`crate::t2`).
    pub refused: [AtomicU64; 32],
    /// The exits of the code, the codes that lost the slot for them, the functions that get no new one.
    pub exits: [AtomicU64; 3],
    /// The codes for a frame that is in a loop, and the frames that went into them.
    pub loops: [AtomicU64; 2],
    /// Guards, generic steps, calls and places of a leave in the published code.
    pub has: [AtomicU64; 4],
}

pub(crate) static OPT: Opt = Opt {
    made: [const { AtomicU64::new(0) }; 4],
    refused: [const { AtomicU64::new(0) }; 32],
    exits: [const { AtomicU64::new(0) }; 3],
    loops: [const { AtomicU64::new(0) }; 2],
    has: [const { AtomicU64::new(0) }; 4],
};

impl Opt {
    /// The lines `t2 ..` of [`detail_lines`]; none if T2 made and refused nothing.
    fn lines(&self) -> Vec<String> {
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let [made, text, bytecode, ns] = self.made.each_ref().map(get);
        let [exits, replaced, retired] = self.exits.each_ref().map(get);
        let [loops, frames] = self.loops.each_ref().map(get);
        let [guards, steps, calls, leaves] = self.has.each_ref().map(get);
        let causes: Vec<String> = (self.refused.iter().map(get).enumerate())
            .filter(|c| c.1 > 0)
            .map(|(cause, n)| format!("{cause}:{n}"))
            .collect();
        if made == 0 && causes.is_empty() {
            return Vec::new();
        }
        let refused: u64 = self.refused.iter().map(get).sum();
        let causes = if causes.is_empty() {
            "-".into()
        } else {
            causes.join(",")
        };
        vec![
            format!(
                "t2 compiled={made} refused={refused} causes={causes} text={text} bytecode={bytecode} us={}",
                ns / 1000
            ),
            format!("t2 exits={exits} replaced={replaced} retired={retired}"),
            format!("t2 loops={loops} frames={frames}"),
            format!("t2 guards={guards} steps={steps} calls={calls} leaves={leaves}"),
        ]
    }
}

/// The codes that T2 published in this process, and the exits of all T2 code.
pub fn opt_counts() -> (u64, u64) {
    let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
    (get(&OPT.made[0]), get(&OPT.exits[0]))
}

/// What the rounds of `crate::end` did in this process.
#[derive(Debug)]
pub(crate) struct Rounds {
    /// Rounds, their time in nanoseconds, the longest one, the functions that went back to T0 and the
    /// chunks given back.
    counts: [AtomicU64; 5],
    /// The functions that got code again after their code ended or found no room.
    pub again: AtomicU64,
    /// The asks for code that found no room (`TierCx::later`).
    pub later: AtomicU64,
}

pub(crate) static ROUNDS: Rounds = Rounds {
    counts: [const { AtomicU64::new(0) }; 5],
    again: AtomicU64::new(0),
    later: AtomicU64::new(0),
};

impl Rounds {
    /// One round took `time`, ended the code of `ended` functions and gave `chunks` chunks back.
    #[cfg_attr(not(feature = "jit"), allow(dead_code))]
    pub(crate) fn add(&self, time: std::time::Duration, ended: usize, chunks: usize) {
        let ns = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
        let [rounds, total, longest, all_ended, all_chunks] = &self.counts;
        rounds.fetch_add(1, Ordering::Relaxed);
        total.fetch_add(ns, Ordering::Relaxed);
        longest.fetch_max(ns, Ordering::Relaxed);
        all_ended.fetch_add(ended as u64, Ordering::Relaxed);
        all_chunks.fetch_add(chunks as u64, Ordering::Relaxed);
    }

    /// Rounds, ended functions, chunks given back, functions that got code again, asks with no room.
    #[cfg(all(test, feature = "jit"))]
    pub(crate) fn totals(&self) -> [u64; 5] {
        let [rounds, _, _, ended, chunks] = &self.counts;
        [rounds, ended, chunks, &self.again, &self.later].map(|n| n.load(Ordering::Relaxed))
    }

    /// The line `t1 ended ..` of [`detail_lines`].
    fn line(&self) -> String {
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let [rounds, total, longest, ended, chunks] = self.counts.each_ref().map(get);
        format!(
            "t1 ended={ended} chunks={chunks} rounds={rounds} us={} longest_us={} again={} later={}",
            total / 1000,
            longest / 1000,
            get(&self.again),
            get(&self.later)
        )
    }
}

/// The lines of the T1 report about sizes, ended code and named steps (a diagnostic, as [`Report`]):
///
/// ```text
/// t1 bytes load=SITES:HIT/MISS/COLD store=.. number=.. context=.. truth=.. step=.. ..
/// t1 refused_text=BYTES largest=BYTES
/// t1 ended=N chunks=N rounds=N us=N longest_us=N again=N later=N     the rounds of crate::end
/// t1 loops=N entered=N     the loop entries in the text, and the frames of T0 that took one
/// t1 named load=N,.. store=N,.. define=N,..     the 14 states of ep9_vm::tier::named_step_counts
/// t2 compiled=N refused=N causes=c:n,.. text=BYTES bytecode=BYTES us=N     T2 (`crate::t2`)
/// t2 exits=N replaced=N retired=N
/// t2 guards=N steps=N calls=N leaves=N
/// ```
///
/// The `named` line only with a count: a build with the `ep9_vm` feature `tier-stats`. The `t2` lines only
/// with `--tier=opt` or `--force-tier=opt`.
pub fn detail_lines() -> Vec<String> {
    let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
    let rows: Vec<String> = TEXT_CLASSES
        .iter()
        .zip(&TEXT_BY_CLASS)
        .map(|(name, row)| {
            let [n, hit, miss, cold] = [0, 1, 2, 3].map(|i| get(&row[i]));
            format!("{name}={n}:{hit}/{miss}/{cold}")
        })
        .collect();
    let mut lines = vec![
        format!("t1 bytes {}", rows.join(" ")),
        format!(
            "t1 refused_text={} largest={}",
            get(&REFUSED_TEXT),
            get(&LARGEST_TEXT)
        ),
        ROUNDS.line(),
        format!("t1 loops={} entered={}", get(&LOOPS), get(&ENTERED)),
    ];
    lines.extend(named_text(&ep9_vm::tier::named_step_counts()));
    lines.extend(OPT.lines());
    lines
}

/// The line `t1 named ..` of [`detail_lines`]; `None` with no count.
fn named_text(counts: &[[u64; 14]; 3]) -> Option<String> {
    let row = |c: &[u64; 14]| c.map(|n| n.to_string()).join(",");
    let [load, store, define] = counts;
    counts.iter().flatten().any(|&n| n > 0).then(|| {
        format!(
            "t1 named load={} store={} define={}",
            row(load),
            row(store),
            row(define)
        )
    })
}

/// The calls of T1 code through the RuntimeTable entries 23, 25 and 26
/// (`ep9_vm::tier::call_frame_counts`): the direct calls, those of a callee that runs in T0, and those
/// that took the slow way, by cause. Not among them: the calls of a plain function that entry 26 leaves
/// to entry 22 (the budget, the stack, the receiver, the realm). `None` with no count: every build
/// without the `ep9_vm` feature `tier-stats`.
pub fn calls_line() -> Option<String> {
    calls_text(ep9_vm::tier::call_frame_counts())
}

/// `t1 calls direct=N t0=N slow=N CAUSE=N ..`.
fn calls_text(counts: [u64; 9]) -> Option<String> {
    let [direct, t0, slow @ ..] = counts;
    let causes = [
        "function", "slot", "count", "realm", "receiver", "budget", "stack",
    ];
    let causes: String = causes
        .iter()
        .zip(slow)
        .map(|(c, n)| format!(" {c}={n}"))
        .collect();
    let slow: u64 = slow.iter().sum();
    (direct + t0 + slow > 0)
        .then(|| format!("t1 calls direct={direct} t0={t0} slow={slow}{causes}"))
}

/// The T1 counts of the process so far: the totals of every isolate (zeros in a build with no
/// T1).
pub fn report() -> Report {
    let mut refused = [0; CAUSES];
    for (n, c) in refused.iter_mut().zip(&REFUSED) {
        *n = c.load(Ordering::Relaxed);
    }
    Report {
        compiled: COMPILED.load(Ordering::Relaxed),
        refused,
        text: TEXT.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_off_is_the_preset_default() {
        crate::permit::grant_for_tests();
        assert_eq!(
            exec_options(ExecOptions::default().preset(), TierFlags::OFF),
            Ok(ExecOptions::default())
        );
        assert_eq!(
            exec_options(Preset::JITLESS, TierFlags::OFF),
            Ok(ExecOptions::jitless())
        );
        assert_eq!(
            exec_options(Preset::JIT, TierFlags::OFF),
            Ok(ExecOptions::jit())
        );
        assert_eq!(TierFlags::default(), TierFlags::OFF);
        assert!(!TierFlags::OFF.on());
    }

    #[test]
    fn tier_flag_errors() {
        crate::permit::grant_for_tests();
        let t1 = TierFlags {
            t1: true,
            force: false,
            ..TierFlags::OFF
        };
        let force = TierFlags {
            t1: false,
            force: true,
            ..TierFlags::OFF
        };
        for flags in [t1, force] {
            assert!(flags.on());
            assert!(exec_options(Preset::JITLESS, flags).is_err());
        }
        #[cfg(not(all(
            feature = "jit",
            any(
                all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
                all(windows, target_arch = "x86_64")
            )
        )))]
        {
            // The build error comes first, whatever the preset.
            for preset in [Preset::JIT, Preset::JITLESS] {
                for flags in [t1, force] {
                    let e = exec_options(preset, flags).unwrap_err();
                    assert!(e.contains("jit feature"), "{e}");
                }
            }
        }
        #[cfg(all(
            feature = "jit",
            any(
                all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
                all(windows, target_arch = "x86_64")
            )
        ))]
        {
            use ep9_vm::{Feedback, tier::TierStart};
            for flags in [t1, force] {
                assert_eq!(
                    exec_options(Preset::JITLESS, flags),
                    Err("T1 needs the jit or the hybrid preset")
                );
            }
            // Equal by the table's address and the start: the form N tables for the match loop,
            // the form T tables for a threaded dispatch. On an Apple M1 the options have the far
            // jumps too.
            let base = ExecOptions::jit().far_jumps(crate::far::jumps());
            use crate::t1::{FORCED, FORCED_T, SAMPLED, SAMPLED_T};
            for (dispatch, (f, s)) in [
                (Dispatch::Match, (&FORCED, &SAMPLED)),
                (Dispatch::Sibling, (&FORCED_T, &SAMPLED_T)),
            ] {
                assert_eq!(
                    exec_options_for(Preset::JIT, force, dispatch),
                    Ok(base.tier_hooks(f, TierStart::FirstEntry)),
                    "{dispatch:?}"
                );
                assert_eq!(
                    exec_options_for(Preset::JIT, t1, dispatch),
                    Ok(base
                        .tier_hooks(s, TierStart::Sampled)
                        .feedback(Feedback::WINDOW)),
                    "{dispatch:?}"
                );
            }
            for flags in [t1, force] {
                assert_eq!(
                    exec_options(Preset::JIT, flags),
                    exec_options_for(Preset::JIT, flags, Dispatch::DEFAULT)
                );
            }
            let both = TierFlags {
                t1: true,
                force: true,
                ..TierFlags::OFF
            };
            assert_eq!(
                exec_options(Preset::JIT, both),
                exec_options(Preset::JIT, force)
            );
            assert_ne!(
                exec_options(Preset::JIT, force),
                exec_options(Preset::JIT, t1)
            );
            assert_ne!(exec_options(Preset::JIT, force), Ok(ExecOptions::jit()));
            // The hybrid preset takes each tier, and its own options without one. T2 takes a function from the
            // baseline code of its unit, so it gets the samples of code also when it is forced.
            assert_eq!(
                exec_options(Preset::HYBRID, TierFlags::OFF),
                Ok(ExecOptions::hybrid())
            );
            let opt = |force| TierFlags {
                t1: !force,
                force,
                opt: true,
            };
            for flags in [t1, force, opt(false), opt(true)] {
                let hybrid = exec_options(Preset::HYBRID, flags).expect("a tier");
                assert_eq!(hybrid.preset(), Preset::HYBRID, "{flags:?}");
                assert!(hybrid.preset().runs_unit_code());
                let jit = exec_options(Preset::JIT, flags).expect("a tier");
                assert_eq!(hybrid.feedback_mode(), jit.feedback_mode(), "{flags:?}");
            }
        }
    }

    #[test]
    fn steps_line_ranks_the_opcodes() {
        let mut n = [0; 256];
        assert_eq!(steps_text(&n), None);
        n[40] = 7;
        n[33] = 9;
        n[2] = 7;
        assert_eq!(steps_text(&n).as_deref(), Some("t1 steps 33:9,2:7,40:7"));
        if !ep9_vm::tier::STATS {
            assert_eq!(steps_line(), None);
        }
    }

    #[test]
    fn head_3b_detail_lines() {
        let mut n = [[0; 14]; 3];
        assert_eq!(named_text(&n), None);
        n[0][13] = 5;
        n[2][1] = 7;
        assert_eq!(
            named_text(&n).as_deref(),
            Some(
                "t1 named load=0,0,0,0,0,0,0,0,0,0,0,0,0,5 store=0,0,0,0,0,0,0,0,0,0,0,0,0,0 \
                 define=0,7,0,0,0,0,0,0,0,0,0,0,0,0"
            )
        );
        let lines = detail_lines();
        assert!(lines[0].starts_with("t1 bytes load="), "{lines:?}");
        assert_eq!(lines[0].split(' ').count(), 2 + TEXT_CLASSES.len());
        assert!(lines[1].starts_with("t1 refused_text="), "{lines:?}");
        assert!(lines[2].starts_with("t1 ended="), "{lines:?}");
        assert!(lines[3].starts_with("t1 loops="), "{lines:?}");
        assert!(ep9_vm::tier::STATS || lines.len() == 4, "{lines:?}");
    }

    #[test]
    fn calls_line_sums_the_causes() {
        assert_eq!(calls_text([0; 9]), None);
        assert_eq!(
            calls_text([9, 8, 1, 2, 3, 4, 5, 6, 7]).as_deref(),
            Some(
                "t1 calls direct=9 t0=8 slow=28 function=1 slot=2 count=3 realm=4 receiver=5 \
                 budget=6 stack=7"
            )
        );
        if !ep9_vm::tier::STATS {
            assert_eq!(calls_line(), None);
        }
    }

    #[test]
    fn tier_report_line() {
        let mut r = Report {
            compiled: 2,
            refused: [0; CAUSES],
            text: 640,
        };
        assert_eq!(r.to_string(), "t1 compiled=2 refused=0 causes=- text=640");
        r.refused[2] = 1;
        assert_eq!(r.to_string(), "t1 compiled=2 refused=1 causes=2:1 text=640");
        r.refused[9] = 3;
        assert_eq!(r.refused_total(), 4);
        assert_eq!(
            r.to_string(),
            "t1 compiled=2 refused=4 causes=2:1,9:3 text=640"
        );
    }
}
