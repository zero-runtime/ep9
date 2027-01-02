//! Command-line flags.

use std::path::PathBuf;

use ep9_frontend::LazyEval;
use ep9_vm::{Dispatch, IsolateConfig};

use crate::{code_cache, units};

pub const VERSION_LINE: &str = concat!("ep9 ", env!("CARGO_PKG_VERSION"));

/// [`usage_text`] adds the lines of `--lazy-eval`.
const USAGE: &str = "\
usage: ep9 [options] <file.js> | -e <code>
       ep9 run [options] <file> [args...]   (`ep9 run --help`; a script named run: `ep9 ./run`)
       ep9 check [arguments...]            (the types of a project, with tsrs: `ep9 check --help`;
                                           a script named check: `ep9 ./check`)
       ep9 snapshot build <file> | check   (the startup snapshot of this program, which `cargo xtask
                                           snapshot` puts inside; EP9_SNAPSHOT=off starts without
                                           it; a script named snapshot: `ep9 ./snapshot`)
       ep9 --inspect-brk[=<port>] <file>   (the debugger: the same as `ep9 run --inspect-brk`)
       ep9 --version

options:
  -e, --eval <code>    run <code> as a script named [eval]
  --module             run the source as a module, with the modules it imports (./ ../ /)
  --strict             run the script as strict code
  --gc-stress[=<n>]    collect garbage before every n-th allocation (default 1) and run the
                       heap verifier after every collection
  --verify-heap        run the heap verifier after every collection
  --gc-stats[=phases]  print GC counts to stderr at exit (=phases: and GC phase times)
  --dispatch <kind>    interpreter dispatch: match, sibling (default: the build default)
  --feedback-threshold <n>
                       calls of a function before it gets a feedback vector (default 8;
                       0 = at the first call, 4294967295 = never)
  --print-bytecode     print the disassembly of the unit before it runs
  --facts-out <file>   after the run, write the feedback facts of the script (or of the entry
                       module) to <file> as an encoded FactSnapshot v0 (H16)
  --stack-size <MiB>   native stack of the isolate thread (default 64; RegExp needs 2 or more)
  --reprl              Fuzzilli REPRL mode (needs a REPRL parent: exits 2 without one)
  -h, --help           print this text
  --version            print the version

exit status: 0 = ok, 1 = compile error or uncaught exception, 2 = usage or I/O error.
host functions: print(...args) writes ToString of each argument, joined by a space, and a
newline to stdout; gc() runs a full garbage collection.
";

/// Where the source comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    Eval(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub source: Source,
    pub module: bool,
    pub strict: bool,
    pub gc_stress: u32, // 0 = off
    pub verify_heap: bool,
    pub dispatch: Dispatch,
    pub feedback_threshold: u32, // `IsolateConfig::feedback_threshold`
    pub print_bytecode: bool,
    pub facts_out: Option<PathBuf>, // `--facts-out`: the FactSnapshot of the main unit after the run
    pub gc_stats: GcStatsMode,
    pub stack_mib: usize,
    /// `--lazy-eval`: the lazy compiler hooks of the isolate (`lazy.rs`).
    pub lazy_eval: LazyEval,
    /// `--lazy-files`: `ep9_frontend::set_lazy_files`.
    pub lazy_files: LazyEval,
    /// `--eval-recognizer`: `ep9_frontend::set_eval_recognizer`.
    pub eval_recognizer: bool,
    pub unit: units::Flags, // `--unit`, `--unit-strict`, `--load-stats`
    pub code_cache: code_cache::Flag,
    /// `--debug-stress` (a test mode, not in the usage text): `Isolate::debug_stress`.
    pub debug_stress: bool,
}

impl Options {
    /// What `--lazy-files` comes to with the other flags: the listing and the facts are of whole
    /// units.
    pub fn files_mode(&self) -> LazyEval {
        let whole = self.print_bytecode || self.facts_out.is_some() || self.debug_stress;
        if whole || self.lazy_eval == LazyEval::Off {
            LazyEval::Off
        } else {
            self.lazy_files
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Run(Options, Tier),
    Version,
    Help,
    /// `--reprl`: the Fuzzilli REPRL loop (reprl.rs). Other flags are ignored, a T1 flag fails.
    Reprl,
    Runtime(Vec<String>), // `run` first: the runtime (runtime.rs) with the arguments after it.
}

fn feedback_threshold(v: &str) -> Result<u32, String> {
    v.parse::<u32>()
        .map_err(|_| format!("bad --feedback-threshold value {v:?} (0..=4294967295)"))
}

fn facts_out(v: &str) -> Result<PathBuf, String> {
    if v.is_empty() {
        return Err("--facts-out needs a file name".into());
    }
    Ok(PathBuf::from(v))
}

fn dispatch(name: &str) -> Result<Dispatch, String> {
    Dispatch::ALL
        .iter()
        .copied()
        .find(|d| d.name() == name)
        .ok_or_else(|| {
            let names: Vec<&str> = Dispatch::ALL.iter().map(|d| d.name()).collect();
            format!(
                "bad --dispatch value {name:?} (one of: {})",
                names.join(", ")
            )
        })
}

fn parse_script(argv: &[String]) -> Result<Command, String> {
    let mut source = None;
    let mut opts = Options {
        source: Source::Eval(String::new()),
        module: false,
        strict: false,
        gc_stress: 0,
        verify_heap: false,
        dispatch: Dispatch::DEFAULT,
        feedback_threshold: IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD,
        print_bytecode: false,
        facts_out: None,
        gc_stats: GcStatsMode::Off,
        stack_mib: 64,
        lazy_eval: LazyEval::DEFAULT,
        lazy_files: LazyEval::FILES,
        eval_recognizer: true,
        unit: units::Flags::default(),
        code_cache: code_cache::Flag::default(),
        debug_stress: false,
    };
    let mut tier = Tier::default();
    let mut it = argv.iter();
    let set_source = |source: &mut Option<Source>, s: Source| {
        if source.is_some() {
            return Err("more than one source (file or -e)".to_string());
        }
        *source = Some(s);
        Ok(())
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            // (behind the source it is no flag of ep9, and an argument in the runtime)
            a if a.starts_with("--inspect") && source.is_none() => {
                return Ok(Command::Runtime(argv.to_vec()));
            }
            "--version" | "-v" => return Ok(Command::Version),
            "--reprl" => {
                // REPRL reads its settings from the environment only (reprl.rs): a tier flag before
                // or after `--reprl` would be dropped, so it is an error (M-R6).
                if argv.iter().any(|a| is_tier_flag(a)) {
                    return Err("--reprl takes no tier flag (set EP9_REPRL_TIER)".into());
                }
                return Ok(Command::Reprl);
            }
            "-e" | "--eval" => {
                let code = it.next().ok_or("-e needs a value")?;
                set_source(&mut source, Source::Eval(code.clone()))?;
            }
            "--module" => opts.module = true,
            "--strict" => opts.strict = true,
            "--unit" => {
                opts.unit.file = units::unit_file(it.next().ok_or("--unit needs a value")?)?
            }
            "--unit-strict" => opts.unit.strict = true,
            "--load-stats" => opts.unit.stats = true,
            "--gc-stress" => opts.gc_stress = 1,
            "--verify-heap" => opts.verify_heap = true,
            "--debug-stress" => opts.debug_stress = true,
            "--print-bytecode" => opts.print_bytecode = true,
            "--gc-stats" => opts.gc_stats = GcStatsMode::Counts,
            "--gc-stats=phases" => opts.gc_stats = GcStatsMode::Phases,
            "--dispatch" => opts.dispatch = dispatch(it.next().ok_or("--dispatch needs a value")?)?,
            "--lazy-eval" => {
                opts.lazy_eval = lazy_eval(it.next().ok_or("--lazy-eval needs a value")?)?;
            }
            "--lazy-files" => {
                let v = it.next().ok_or("--lazy-files needs a value")?;
                opts.lazy_files = lazy_switch("--lazy-files", v)?;
            }
            "--eval-recognizer" => {
                let v = it.next().ok_or("--eval-recognizer needs a value")?;
                opts.eval_recognizer = eval_recognizer(v)?;
            }
            "--feedback-threshold" => {
                let v = it.next().ok_or("--feedback-threshold needs a value")?;
                opts.feedback_threshold = feedback_threshold(v)?;
            }
            "--facts-out" => {
                opts.facts_out = Some(facts_out(it.next().ok_or("--facts-out needs a value")?)?);
            }
            "--stack-size" => {
                let v = it.next().ok_or("--stack-size needs a value")?;
                opts.stack_mib = v
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=4096).contains(n))
                    .ok_or_else(|| format!("bad --stack-size value {v:?} (1..=4096)"))?;
            }
            a if a.starts_with("--unit=") => {
                opts.unit.file = units::unit_file(&a["--unit=".len()..])?;
            }
            a if a.starts_with("--gc-stress=") => {
                let v = &a["--gc-stress=".len()..];
                opts.gc_stress = v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("bad --gc-stress value {v:?}"))?;
            }
            a if a.starts_with("--dispatch=") => {
                opts.dispatch = dispatch(&a["--dispatch=".len()..])?;
            }
            a if a.starts_with("--lazy-eval=") => {
                opts.lazy_eval = lazy_eval(&a["--lazy-eval=".len()..])?;
            }
            a if a.starts_with("--lazy-files=") => {
                opts.lazy_files = lazy_switch("--lazy-files", &a["--lazy-files=".len()..])?;
            }
            a if a.starts_with("--eval-recognizer=") => {
                opts.eval_recognizer = eval_recognizer(&a["--eval-recognizer=".len()..])?;
            }
            a if a.starts_with("--facts-out=") => {
                opts.facts_out = Some(facts_out(&a["--facts-out=".len()..])?);
            }
            a if a.starts_with("--feedback-threshold=") => {
                opts.feedback_threshold = feedback_threshold(&a["--feedback-threshold=".len()..])?;
            }
            a if a.starts_with('-') && a != "-" => {
                let known = parse_tier_flag(a, &mut it, &mut tier);
                match known.or_else(|| opts.code_cache.take(a)) {
                    Some(res) => res?,
                    None => return Err(format!("unknown flag {a:?}")),
                }
            }
            file => set_source(&mut source, Source::File(PathBuf::from(file)))?,
        }
    }
    if opts.module && opts.strict {
        return Err("--module and --strict do not go together (module code is strict)".into());
    }
    opts.source = source.ok_or("no file and no -e")?;
    opts.unit.check(&opts.source)?;
    if opts.gc_stress > 0 {
        opts.verify_heap = true;
    }
    let tier = whole_tier(tier)?;
    Ok(Command::Run(opts, tier))
}

/// `--gc-stats`: what the run prints to stderr at exit (run.rs, `gc_stats_text`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GcStatsMode {
    /// Nothing (no flag).
    #[default]
    Off,
    /// `--gc-stats`: the counts line `ep9: gc collections=.. freed_cells=.. allocated_bytes=..`.
    Counts,
    /// `--gc-stats=phases`: the counts line, then the 3 `ep9: gc-phase v=1` lines of the GC
    /// phase stats (`ep9_heap::GcPhaseStats::lines`). The switch of the stats is on for the run.
    Phases,
}

/// The command line, but the word `check`, which `main` takes before this (`check.rs`). `run` is a
/// command as the first argument only, and what is behind it is for the runtime; any other first
/// argument is a flag or the source of [`parse_script`], where `--inspect`, `--inspect-brk` and
/// `--inspect-port` send the whole line to the runtime, which has the debugger.
pub fn parse(argv: &[String]) -> Result<Command, String> {
    match argv.split_first() {
        Some((first, rest)) if first == "run" => Ok(Command::Runtime(rest.to_vec())),
        _ => parse_script(argv),
    }
}

fn lazy_eval(v: &str) -> Result<LazyEval, String> {
    lazy_switch("--lazy-eval", v)
}

/// The value of the switch `flag`.
fn lazy_switch(flag: &str, v: &str) -> Result<LazyEval, String> {
    LazyEval::from_name(v).ok_or_else(|| format!("bad {flag} value {v:?} (one of: off, on, force)"))
}

fn eval_recognizer(v: &str) -> Result<bool, String> {
    match v {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!(
            "bad --eval-recognizer value {v:?} (one of: off, on)"
        )),
    }
}

/// The usage text: [`USAGE`] with the lines of `--lazy-eval` and `--eval-recognizer` before those
/// of `--reprl`. They name the default from [`LazyEval::DEFAULT`], never by hand.
pub fn usage_text() -> String {
    let lazy = format!(
        "  --lazy-eval <mode>   eval code compiles its inner functions at their first call: off, on
                       (eval code of {} KiB or more) or force (all eval code and
                       Function() bodies); default: {}
  --lazy-files <mode>  the same for a sloppy script and for modules: off, on (a file of {} KiB or
                       more) or force (all); off with --lazy-eval off, --print-bytecode and
                       --facts-out; default: {}
  --eval-recognizer <on|off>  a lazy eval text whose functions one fast pass proves valid is
                       parsed without their bodies; default: on
",
        LazyEval::MIN_TEXT / 1024,
        LazyEval::DEFAULT.name(),
        ep9_frontend::MIN_FILE / 1024,
        LazyEval::FILES.name()
    );
    USAGE.replacen("  --reprl ", &format!("{lazy}  --reprl "), 1)
}

/// The `--version` text: [`VERSION_LINE`], then the build line `features <list>; preset <name>`
/// of `ep9_vm::build_info()` (MC-w17-5; "features none" when no ep9_vm feature is on).
/// tools/bench (kernels.mjs, run.mjs, ep9-bench) copies the second line into its JSON as
/// `engine_build`.
pub fn version_text() -> String {
    format!("{VERSION_LINE}\n{}\n", ep9_vm::build_info())
}

/// The tier flags of a run (W1-7; the T1 S4 design, section 10). The default is OFF: no tier
/// hooks, T0 only (DL FWD-MAIN item 5: hooks by a flag only, until the M5a read row).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tier {
    /// `--tier=baseline` and `--tier=opt`, `--force-tier=baseline` and `--force-tier=opt`
    /// (`ep9_tier::exec_options`).
    pub flags: ep9_tier::TierFlags,
    /// `--tier=interpreter`: T0 only, whatever the default is. No T1 flag goes with it.
    pub t0: bool,
    /// `--tier-report`: print the T1 counts of the run to stderr at exit.
    pub report: bool,
    /// `--jitless`: the jitless preset, also in an ep9 with a JIT. The ep9 without one has no other.
    pub jitless: bool,
    /// `--hybrid`: the hybrid preset. With no other tier flag it is `--tier=opt`.
    pub hybrid: bool,
}

impl Tier {
    /// The preset of the run.
    pub fn preset(self) -> ep9_vm::Preset {
        if self.jitless {
            ep9_vm::Preset::JITLESS
        } else if self.hybrid {
            ep9_vm::Preset::HYBRID
        } else {
            ep9_vm::ExecOptions::default().preset()
        }
    }
}

/// The usage lines of the tier flags (after [`USAGE`]). The flags are a diagnostic: the report
/// line has no fixed format.
pub const TIER_USAGE: &str = "
Tier flags (a diagnostic; default: --tier=interpreter; exit 2 with --reprl, and for baseline and opt
in a build with no T1):
  --tier=interpreter   T0 only: no JIT code
  --tier=baseline      T0, and compile a hot function to T1 code (one with a feedback vector that
                       runs at a budget poll)
  --tier=opt           as baseline, and compile a function that is hot in T1 code to T2 code, the
                       optimizer
  --force-tier=baseline
                       compile each function to T1 code at its first call
  --force-tier=opt     compile each function to T2 code after its first run; T0 records and polls at each
                       call and each pass of a loop (slow, for tests)
  --tier-report        at exit, print the counts of T1 and T2 to stderr (\"ep9: t1 compiled=N
                       refused=M causes=... text=BYTES\"); needs --tier=baseline, --tier=opt or
                       --force-tier
  --jitless            run with no JIT: the interpreter, and the native code of the units that have
                       some; not with --tier or --force-tier
  --hybrid             a function starts in the native code of its unit, and the JIT takes it over where
                       there is none or where its guesses were wrong; with --tier or --force-tier of
                       baseline or opt (default: opt)
";

/// Parses one tier flag (`--tier`, `--force-tier`, `--tier-report`, or `--tier=` / `--force-tier=`).
/// Returns `None` if `arg` is not a tier flag.
pub(crate) fn parse_tier_flag(
    arg: &str,
    it: &mut std::slice::Iter<'_, String>,
    tier: &mut Tier,
) -> Option<Result<(), String>> {
    match arg {
        "--tier" => Some(
            it.next()
                .ok_or_else(|| "--tier needs a value".to_string())
                .and_then(|v| set_tier(tier, v)),
        ),
        "--force-tier" => Some(
            it.next()
                .ok_or_else(|| "--force-tier needs a value".to_string())
                .and_then(|v| set_force_tier(tier, v)),
        ),
        "--tier-report" => {
            tier.report = true;
            Some(Ok(()))
        }
        "--jitless" => {
            tier.jitless = true;
            Some(Ok(()))
        }
        "--hybrid" => {
            tier.hybrid = true;
            Some(Ok(()))
        }
        a if a.starts_with("--tier=") => Some(set_tier(tier, &a["--tier=".len()..])),
        a if a.starts_with("--force-tier=") => {
            Some(set_force_tier(tier, &a["--force-tier=".len()..]))
        }
        _ => None,
    }
}

/// The tier flags of a run from those of its command line: `--hybrid` alone is with `--tier=opt`.
pub(crate) fn whole_tier(mut tier: Tier) -> Result<Tier, String> {
    if tier.hybrid && !tier.t0 && !tier.flags.on() {
        (tier.flags.t1, tier.flags.opt) = (true, true);
    }
    check_tier(tier)?;
    Ok(tier)
}

/// Checks that the combined tier flags are consistent.
pub(crate) fn check_tier(tier: Tier) -> Result<(), String> {
    if tier.t0 && tier.flags.on() {
        return Err("--tier=interpreter and --force-tier do not go together".into());
    }
    if tier.hybrid && tier.jitless {
        return Err("--hybrid and --jitless do not go together".into());
    }
    if tier.hybrid && tier.t0 {
        return Err("--hybrid needs a JIT: it does not go with --tier=interpreter".into());
    }
    if tier.report && !tier.flags.on() {
        return Err("--tier-report needs --tier=baseline, --tier=opt or --force-tier".into());
    }
    if tier.jitless && tier.flags.on() {
        return Err("--jitless does not go with --tier or --force-tier".into());
    }
    Ok(())
}

/// True if `a` is a tier flag: `--tier`, `--force-tier`, `--tier-report`, or a `--tier=` or
/// `--force-tier=` form.
fn is_tier_flag(a: &str) -> bool {
    matches!(
        a,
        "--tier" | "--force-tier" | "--tier-report" | "--jitless" | "--hybrid"
    ) || a.starts_with("--tier=")
        || a.starts_with("--force-tier=")
}

/// The value of `--tier`: `interpreter` (T0 only), `baseline` (T1) or `opt` (T1 and T2). The last one wins.
fn set_tier(tier: &mut Tier, v: &str) -> Result<(), String> {
    tier.t0 = v == "interpreter";
    tier.flags.t1 = matches!(v, "baseline" | "opt");
    tier.flags.opt = v == "opt";
    if tier.t0 || tier.flags.t1 {
        Ok(())
    } else {
        Err(format!(
            "bad --tier value {v:?} (one of: interpreter, baseline, opt)"
        ))
    }
}

/// The value of `--force-tier`: `baseline` (T1) or `opt` (T2).
fn set_force_tier(tier: &mut Tier, v: &str) -> Result<(), String> {
    tier.flags.force = matches!(v, "baseline" | "opt");
    tier.flags.opt = v == "opt";
    if tier.flags.force {
        Ok(())
    } else {
        Err(format!(
            "bad --force-tier value {v:?} (one of: baseline, opt)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Options, String> {
        run_tier(args).map(|(o, _)| o)
    }

    fn run_tier(args: &[&str]) -> Result<(Options, Tier), String> {
        let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
        match parse(&argv)? {
            Command::Run(o, t) => Ok((o, t)),
            other => Err(format!("{other:?}")),
        }
    }

    #[test]
    fn sources_and_flags() {
        let o = run(&["a.js"]).unwrap();
        assert_eq!(o.source, Source::File("a.js".into()));
        assert_eq!((o.gc_stress, o.verify_heap), (0, false));
        let o = run(&["--gc-stress", "-e", "1"]).unwrap();
        assert_eq!(o.source, Source::Eval("1".into()));
        assert_eq!((o.gc_stress, o.verify_heap), (1, true));
        assert_eq!(run(&["--gc-stress=7", "x.js"]).unwrap().gc_stress, 7);
        assert_eq!(
            run(&["--dispatch", "sibling", "x.js"]).unwrap().dispatch,
            Dispatch::Sibling
        );
        assert!(run(&["--strict", "x.js"]).unwrap().strict);
        assert!(run(&["--module", "x.js"]).unwrap().module);
        assert_eq!(run(&["x.js"]).unwrap().facts_out, None);
        assert_eq!(
            run(&["--facts-out", "f.bin", "x.js"]).unwrap().facts_out,
            Some(PathBuf::from("f.bin"))
        );
        assert_eq!(
            run(&["-e", "1", "--facts-out=f.bin"]).unwrap().facts_out,
            Some(PathBuf::from("f.bin"))
        );
        assert_eq!(run(&["x.js"]).unwrap().unit, units::Flags::default());
        for args in [
            &["--unit", "x.ep9u", "--unit-strict", "--load-stats", "x.js"][..],
            &["x.js", "--load-stats", "--unit=x.ep9u", "--unit-strict"],
        ] {
            let want = units::Flags {
                file: Some("x.ep9u".into()),
                strict: true,
                stats: true,
            };
            assert_eq!(run(args).unwrap().unit, want);
        }
        assert_eq!(
            run(&["x.js"]).unwrap().feedback_threshold,
            IsolateConfig::default().feedback_threshold
        );
        assert_eq!(
            run(&["--feedback-threshold", "0", "x.js"])
                .unwrap()
                .feedback_threshold,
            0
        );
        assert_eq!(
            run(&["--feedback-threshold=4294967295", "x.js"])
                .unwrap()
                .feedback_threshold,
            u32::MAX
        );
        assert_eq!(run(&["x.js"]).unwrap().lazy_eval, LazyEval::DEFAULT);
        for l in LazyEval::ALL {
            let joined = format!("--lazy-eval={}", l.name());
            assert_eq!(run(&[&joined, "-e", "1"]).unwrap().lazy_eval, l);
            let o = run(&["--lazy-eval", l.name(), "x.js"]).unwrap();
            assert_eq!(o.lazy_eval, l);
            let joined = format!("--lazy-files={}", l.name());
            assert_eq!(run(&[&joined, "-e", "1"]).unwrap().files_mode(), l);
            let o = run(&["--lazy-files", l.name(), "x.js"]).unwrap();
            assert_eq!(o.lazy_files, l);
        }
        assert_eq!(run(&["x.js"]).unwrap().files_mode(), LazyEval::FILES);
        for whole in ["--print-bytecode", "--facts-out=f.bin", "--lazy-eval=off"] {
            let o = run(&["--lazy-files=force", whole, "x.js"]).unwrap();
            assert_eq!(o.files_mode(), LazyEval::Off, "{whole}");
        }
        assert!(run(&["x.js"]).unwrap().eval_recognizer);
        for (v, on) in [("on", true), ("off", false)] {
            let joined = format!("--eval-recognizer={v}");
            assert_eq!(run(&[&joined, "x.js"]).unwrap().eval_recognizer, on);
            let o = run(&["--eval-recognizer", v, "x.js"]).unwrap();
            assert_eq!(o.eval_recognizer, on);
        }
    }

    #[test]
    fn errors() {
        assert!(run(&[]).is_err());
        assert!(run(&["a.js", "b.js"]).is_err());
        assert!(run(&["-e"]).is_err());
        assert!(run(&["--gc-stress=0", "a.js"]).is_err());
        assert!(run(&["--dispatch", "jit", "a.js"]).is_err());
        assert!(run(&["--feedback-threshold", "-1", "a.js"]).is_err());
        assert!(run(&["--feedback-threshold=x", "a.js"]).is_err());
        assert!(run(&["--feedback-threshold"]).is_err());
        assert!(run(&["--bogus", "a.js"]).is_err());
        assert!(run(&["a.js", "--facts-out"]).is_err());
        assert!(run(&["--facts-out=", "a.js"]).is_err());
        assert!(run(&["--module", "--strict", "a.js"]).is_err());
        assert!(run(&["--lazy-eval", "yes", "a.js"]).is_err());
        assert!(run(&["--lazy-eval=", "a.js"]).is_err());
        assert!(run(&["a.js", "--lazy-eval"]).is_err());
        assert!(run(&["--lazy-files", "yes", "a.js"]).is_err());
        assert!(run(&["--lazy-files=", "a.js"]).is_err());
        assert!(run(&["a.js", "--lazy-files"]).is_err());
        assert!(run(&["--eval-recognizer=yes", "a.js"]).is_err());
        assert!(run(&["a.js", "--eval-recognizer"]).is_err());
        for bad in [
            &["--unit"][..],
            &["--unit=", "a.js"],
            &["--unit", "a.ep9u"],
            &["--unit", "a.ep9u", "-e", "1"],
            &["--unit-strict", "a.js"],
            // The folder of units is a flag of `ep9 run`.
            &["--unit-dir", "u", "a.js"],
        ] {
            assert!(run(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse(&["--version".into()]).unwrap(), Command::Version);
        assert_eq!(parse(&["-h".into()]).unwrap(), Command::Help);
        assert_eq!(parse(&["--reprl".into()]).unwrap(), Command::Reprl);
    }

    /// C1: `--gc-stats` and `--gc-stats=phases`; any other value is an unknown flag.
    #[test]
    fn gc_stats_modes() {
        assert_eq!(run(&["a.js"]).unwrap().gc_stats, GcStatsMode::Off);
        assert_eq!(GcStatsMode::default(), GcStatsMode::Off);
        assert_eq!(
            run(&["--gc-stats", "a.js"]).unwrap().gc_stats,
            GcStatsMode::Counts
        );
        assert_eq!(
            run(&["--gc-stats=phases", "a.js"]).unwrap().gc_stats,
            GcStatsMode::Phases
        );
        assert_eq!(
            run(&["--gc-stats=x", "a.js"]),
            Err("unknown flag \"--gc-stats=x\"".to_string())
        );
        assert!(run(&["--gc-stats=", "a.js"]).is_err());
    }

    /// `run` is the runtime as the first argument only; what is behind it is not read here.
    #[test]
    fn run_is_the_runtime() {
        let parse = |args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            parse(&argv)
        };
        assert_eq!(parse(&["run"]), Ok(Command::Runtime(Vec::new())));
        assert_eq!(
            parse(&["run", "--bogus", "a.mjs", "run", "--version"]),
            Ok(Command::Runtime(
                ["--bogus", "a.mjs", "run", "--version"]
                    .map(String::from)
                    .to_vec()
            ))
        );
        for (args, want) in [
            (&["--strict", "run"][..], Source::File("run".into())),
            (&["./run"], Source::File("./run".into())),
            (&["-e", "run"], Source::Eval("run".into())),
        ] {
            assert_eq!(run(args).unwrap().source, want);
        }
    }

    /// The debugger is a part of the runtime: `--inspect` among the first flags sends the line there.
    #[test]
    fn the_debugger_is_in_the_runtime() {
        let parse = |args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            (parse(&argv), argv)
        };
        for args in [
            &["--inspect", "a.js"][..],
            &["--force-tier=baseline", "--inspect-brk=0", "a.js", "b"],
            &["--inspect-port=0", "-e", "1"],
        ] {
            let (got, argv) = parse(args);
            assert_eq!(got, Ok(Command::Runtime(argv)));
        }
        // The text of `-e` is no flag.
        let source = run(&["-e", "--inspect"]).unwrap().source;
        assert_eq!(source, Source::Eval("--inspect".into()));
    }

    /// The usage text has the `--lazy-eval` lines once, with the default of the engine.
    #[test]
    fn the_usage_text_names_the_lazy_eval_default() {
        let t = usage_text();
        assert_eq!(t.matches("  --lazy-eval <mode>").count(), 1, "{t}");
        let default = format!(
            "bodies); default: {}\n  --lazy-files ",
            LazyEval::DEFAULT.name()
        );
        let files = format!(
            "--facts-out; default: {}\n  --eval-recognizer ",
            LazyEval::FILES.name()
        );
        assert!(t.contains(&files), "{t}");
        assert!(t.contains("default: on\n  --reprl "), "{t}");
        assert!(t.contains(&default), "{t}");
    }

    /// Two lines: the version, then the build (the default ep9 has the jit feature and
    /// preset; the jitless one has neither).
    #[test]
    fn version_text_names_the_build() {
        let t = version_text();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 2, "{t}");
        assert_eq!(lines[0], VERSION_LINE);
        if cfg!(feature = "jit") {
            assert!(lines[1].starts_with("features jit"), "{t}");
            assert!(lines[1].ends_with("; preset jit"), "{t}");
        } else {
            // `none`, or `rx1` when RX1 is the RegExp backend (H27); never `jit` or `rx0`.
            let features = lines[1]
                .strip_prefix("features ")
                .and_then(|l| l.strip_suffix("; preset jitless"))
                .unwrap_or_else(|| panic!("{t}"));
            assert!(matches!(features, "none" | "rx1"), "{t}");
        }
    }

    /// The tier flags (T-A1): both forms of each, T0 only by default; another value,
    /// `--tier-report` with no T1 and `--tier=interpreter` with the forced tier are usage errors.
    #[test]
    fn tier_flags_parse() {
        use ep9_tier::TierFlags;
        let tier = |a: &[&str]| run_tier(a).map(|(_, t)| t);
        assert_eq!(tier(&["x.js"]), Ok(Tier::default()));
        assert_eq!(Tier::default().flags, TierFlags::OFF);
        assert!(!Tier::default().report);
        for args in [
            &["--tier=interpreter", "x.js"][..],
            &["--tier", "interpreter", "x.js"][..],
            &["--tier=baseline", "--tier=interpreter", "x.js"][..],
        ] {
            let t = tier(args).unwrap();
            assert_eq!((t.flags, t.t0), (TierFlags::OFF, true), "{args:?}");
        }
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
        for args in [
            &["--tier=baseline", "x.js"][..],
            &["--tier", "baseline", "x.js"][..],
            &["--tier=interpreter", "--tier=baseline", "x.js"][..],
        ] {
            let t = tier(args).unwrap();
            assert_eq!((t.flags, t.t0), (t1, false), "{args:?}");
        }
        for args in [
            &["--force-tier=baseline", "x.js"][..],
            &["-e", "1", "--force-tier", "baseline"][..],
        ] {
            assert_eq!(tier(args).unwrap().flags, force, "{args:?}");
        }
        let t = tier(&["--force-tier=baseline", "--tier-report", "x.js"]).unwrap();
        assert_eq!((t.flags, t.report), (force, true));
        let t = tier(&["--tier-report", "--tier", "baseline", "x.js"]).unwrap();
        assert_eq!((t.flags, t.report), (t1, true));
        assert_eq!(
            run(&["--force-tier=baseline", "--gc-stress", "x.js"])
                .unwrap()
                .gc_stress,
            1
        );
        // T2: with the sampled tier it comes after T1, with the forced one it is alone.
        let opt = |f: TierFlags| TierFlags { opt: true, ..f };
        for args in [
            &["--tier=opt", "x.js"][..],
            &["--tier=baseline", "--tier", "opt", "x.js"][..],
        ] {
            assert_eq!(tier(args).unwrap().flags, opt(t1), "{args:?}");
        }
        for args in [
            &["--force-tier=opt", "x.js"][..],
            &["--force-tier", "opt", "--tier-report", "x.js"][..],
        ] {
            assert_eq!(tier(args).unwrap().flags, opt(force), "{args:?}");
        }
        assert_eq!(
            tier(&["--tier=opt", "--tier=baseline", "x.js"])
                .unwrap()
                .flags,
            t1
        );
        for args in [
            &["--tier-report", "x.js"][..],
            &["--tier=interpreter", "--tier-report", "x.js"][..],
            &["--tier=interpreter", "--force-tier=baseline", "x.js"][..],
            &["--force-tier=baseline", "--tier=interpreter", "x.js"][..],
            &["--force-tier=interpreter", "x.js"][..],
            &["--force-tier=maglev", "x.js"][..],
            &["--tier=interpreter", "--force-tier=opt", "x.js"][..],
            &["--tier=x", "x.js"][..],
            &["--tier=", "x.js"][..],
            &["x.js", "--tier"][..],
            &["x.js", "--force-tier"][..],
        ] {
            assert!(tier(args).is_err(), "{args:?}");
        }
    }

    /// `--jitless` gives the jitless preset in every build; with a T1 flag it is a usage error.
    #[test]
    fn the_jitless_flag_gives_the_jitless_preset() {
        let tier = |a: &[&str]| run_tier(a).map(|(_, t)| t);
        let build = ep9_vm::ExecOptions::default().preset();
        assert_eq!(tier(&["x.js"]).unwrap().preset(), build);
        let t = tier(&["--jitless", "x.js"]).unwrap();
        assert!(t.jitless && !t.flags.on());
        assert_eq!(t.preset(), ep9_vm::Preset::JITLESS);
        for args in [
            &["--jitless", "--tier=baseline", "x.js"][..],
            &["--force-tier=baseline", "--jitless", "x.js"][..],
            &["--jitless", "--tier-report", "x.js"][..],
        ] {
            assert!(tier(args).is_err(), "{args:?}");
        }
    }

    /// `--hybrid` is the hybrid preset with both JITs, or with the tiers that another flag names. With no JIT
    /// there is no such run.
    #[test]
    fn the_hybrid_flag_gives_the_hybrid_preset() {
        let tier = |a: &[&str]| run_tier(a).map(|(_, t)| t);
        for (args, opt, force) in [
            (&["--hybrid", "x.js"][..], true, false),
            (&["--hybrid", "--tier=opt", "x.js"], true, false),
            (&["--tier=baseline", "--hybrid", "x.js"], false, false),
            (&["--hybrid", "--force-tier=opt", "x.js"], true, true),
            (&["--hybrid", "--force-tier=baseline", "x.js"], false, true),
        ] {
            let t = tier(args).unwrap();
            assert_eq!(t.preset(), ep9_vm::Preset::HYBRID, "{args:?}");
            assert_eq!(
                (t.flags.on(), t.flags.opt, t.flags.force),
                (true, opt, force),
                "{args:?}"
            );
        }
        assert!(tier(&["--hybrid", "--tier-report", "x.js"]).unwrap().report);
        for args in [
            &["--hybrid", "--jitless", "x.js"][..],
            &["--hybrid", "--tier=interpreter", "x.js"][..],
        ] {
            assert!(tier(args).is_err(), "{args:?}");
        }
    }

    /// `--reprl` with a tier flag before or after it is a usage error (EP9_REPRL_TIER, M-R6);
    /// `--reprl` still ignores the other flags.
    #[test]
    fn reprl_takes_no_tier_flag() {
        let cmd = |a: &[&str]| parse(&a.iter().map(ToString::to_string).collect::<Vec<_>>());
        for args in [
            &["--force-tier=baseline", "--reprl"][..],
            &["--reprl", "--force-tier=baseline"][..],
            &["--reprl", "--force-tier", "baseline"][..],
            &["--tier", "baseline", "--reprl"][..],
            &["--reprl", "--tier=baseline"][..],
            &["--tier=interpreter", "--reprl"][..],
            &["--reprl", "--tier=interpreter"][..],
            &["--tier-report", "--reprl"][..],
            &["--reprl", "--tier-report"][..],
            &["--reprl", "--hybrid"][..],
        ] {
            assert!(cmd(args).is_err(), "{args:?}");
        }
        assert_eq!(cmd(&["--gc-stress", "--reprl"]), Ok(Command::Reprl));
        assert_eq!(cmd(&["--reprl", "x.js"]), Ok(Command::Reprl));
    }
}
