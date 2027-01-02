//! The `ep9` binary: run, repl, eval, check, snapshot build, test262 host, Fuzzilli REPRL and
//! the JSC-shell API, with the flags `--jitless`, `--unit` and `--profile-out`.
//!
//! M0 (week 3): `ep9 <file.js>` and `ep9 -e <code>` run one script through the whole engine.
//! `ep9 run <file>` runs a program in the runtime `ep9_rt` (`runtime.rs`, H40); what follows is
//! about the first form. `ep9 check` gives its place to the type checker tsrs (`check.rs`).
//!
//! ```text
//! source --ep9_frontend::compile--> VerifiedUnit --Cx::run_script, then the jobs--> result
//!   compile error   -> "file:line:col: SyntaxError: ..." / "RangeError: ..."   exit 1
//!   uncaught throw  -> "Uncaught file:line:col: Name: message" + stack lines  exit 1
//!   bad flag, I/O   -> usage text                                             exit 2
//! ```
//!
//! The isolate runs on its own thread with a fixed native stack (`--stack-size`, default
//! 64 MiB), so the stack-limit RangeError behaves the same on every target (the main thread
//! of a Windows process has only 1 MiB).
//!
//! Only 2 modules may opt out of the lint below: the Fuzzilli REPRL mode (`reprl`) needs raw
//! fds, shared memory and exported sancov callbacks, and `snapshot` vouches for the startup snapshot
//! inside this program file. A crate-level `forbid` cannot be relaxed for one module, so the crate
//! uses `deny` and these two have the `allow`.
#![deny(unsafe_code)]

mod args;
mod check;
mod code_cache;
mod lazy;
#[allow(unsafe_code)]
mod reprl;
mod run;
mod runtime;
#[allow(unsafe_code)]
mod snapshot;
mod units;

use std::ffi::OsString;
use std::process::ExitCode;

/// An argument of every other command: Unicode text, or a panic as in [`std::env::args`].
fn unicode(argument: OsString) -> String {
    argument
        .into_string()
        .expect("the arguments of ep9 are Unicode text")
}

fn main() -> ExitCode {
    let mut argv = std::env::args_os();
    let program = argv.next();
    let argv: Vec<OsString> = argv.collect();
    // node's command line: a program of `ep9 run` started this process, or its name is `node`. Every other
    // `ep9 <file>` is the shell of the engine, which test262 and the tools need.
    if ep9_rt::cli::is_node(program.as_deref()) {
        ep9_platform::raise_open_file_limit();
        let program = program.unwrap_or_else(|| "node".into());
        let argv: Vec<String> = argv
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        return runtime::main_as_node(&program.to_string_lossy(), &argv);
    }
    // First, because an argument of the checker can be a file name that is no Unicode text.
    if let Some(rest) = check::arguments(&argv) {
        return check::main(rest);
    }
    let argv: Vec<String> = argv.into_iter().map(unicode).collect();
    if let [first, rest @ ..] = &argv[..]
        && first == "snapshot"
    {
        return snapshot::main(rest);
    }
    let command = args::parse(&argv);
    if let Ok(args::Command::Run(..) | args::Command::Runtime(_)) = command {
        // As node at its start: a program can open more files than the shell gives (1,024, macOS 256).
        ep9_platform::raise_open_file_limit();
    }
    let (opts, tier) = match command {
        Ok(args::Command::Run(opts, tier)) => (opts, tier),
        Ok(args::Command::Version) => {
            print!("{}", args::version_text());
            // P0-BUILDID: the freshness line of build.rs ("commit <sha> clean|dirty", or
            // "commit unknown") on stderr; stdout keeps the two lines its readers parse.
            eprintln!("ep9 build: {}", env!("EP9_FRESHNESS"));
            return ExitCode::SUCCESS;
        }
        Ok(args::Command::Help) => {
            print!("{}{}{}", args::usage_text(), args::TIER_USAGE, units::USAGE);
            print!("{}", code_cache::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(args::Command::Reprl) => return ExitCode::from(reprl::main()),
        Ok(args::Command::Runtime(argv)) => return runtime::main(&argv),
        Err(msg) => {
            eprintln!(
                "ep9: {msg}\n\n{}{}{}",
                args::usage_text(),
                args::TIER_USAGE,
                units::USAGE
            );
            eprint!("{}", code_cache::USAGE);
            return ExitCode::from(2);
        }
    };
    // The process permit (doc 13 L-P), once, before the first isolate: T1 only with a T1 flag.
    if let Err(msg) = ep9_tier::set_permit(permit_of(tier)) {
        eprintln!("ep9: {msg}");
        return ExitCode::from(run::EXIT_USAGE);
    }
    match exec_of(tier, opts.facts_out.is_some(), opts.dispatch) {
        Ok(exec) => run::set_exec(exec),
        Err(msg) => {
            eprintln!("ep9: {msg}");
            return ExitCode::from(run::EXIT_USAGE);
        }
    }
    code_cache::set_up(opts.code_cache.clone(), false);
    ExitCode::from(run::main(opts, tier.report.then_some(tier_report)))
}

/// `--tier-report`: the T1 counts of the process, after its one run.
fn tier_report() {
    // A `tier-stats` build of `ep9_vm` only; the T1 counts stay the last line.
    for line in [ep9_tier::steps_line(), ep9_tier::calls_line()]
        .into_iter()
        .flatten()
    {
        eprintln!("ep9: {line}");
    }
    for line in ep9_tier::detail_lines() {
        eprintln!("ep9: {line}");
    }
    eprintln!("ep9: {}", ep9_tier::report());
}

/// The execution options of a run with the T1 flags `tier` (W1-7): no flag gives the preset's
/// own options, as `Isolate::new` used; a flag this build cannot run is an error (M-R6), never
/// a silent T0 run. `facts`: the run writes its facts (`--facts-out`). `dispatch` is the dispatch
/// of the run's isolate: the T1 code form follows it.
fn exec_of(
    tier: args::Tier,
    facts: bool,
    dispatch: ep9_vm::Dispatch,
) -> Result<ep9_vm::ExecOptions, &'static str> {
    let exec = ep9_tier::exec_options_for(tier.preset(), tier.flags, dispatch)?;
    Ok(needed_feedback(exec, tier, facts))
}

/// `exec` with no more type feedback than the run needs (MODES-D11): T0 runs its record hooks
/// only if something reads the records, which is T1 (a flag of `tier`) or `--facts-out` (`facts`). With no
/// reader the run is as one of the jitless preset: `ics_only`. T1 needs less than a profile
/// (`Feedback::WINDOW`) and `--jitless` alone gives `ics_only`, so `--facts-out` asks for each record of the
/// run, the same ones in each run. (An `ep9` that is built without a JIT stays at `ics_only`.)
fn needed_feedback(
    exec: ep9_vm::ExecOptions,
    tier: args::Tier,
    facts: bool,
) -> ep9_vm::ExecOptions {
    use ep9_vm::Feedback;
    let exec = if facts { exec.stable_facts() } else { exec };
    if !tier.flags.on() && !facts {
        exec.feedback(Feedback::ICS_ONLY)
    } else if facts && (tier.jitless || exec.feedback_mode() == Feedback::WINDOW) {
        exec.feedback(Feedback::FULL)
    } else {
        exec
    }
}

/// The process permit of a run with the tier flags `tier` (doc 13 L-P): the producers that they ask for,
/// so none by default.
fn permit_of(tier: args::Tier) -> ep9_tier::Permit {
    ep9_tier::Permit::of(tier.flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier_of(a: &[&str]) -> args::Tier {
        let argv: Vec<String> = a.iter().map(ToString::to_string).collect();
        match args::parse(&argv) {
            Ok(args::Command::Run(_, tier)) => tier,
            other => panic!("{a:?}: {other:?}"),
        }
    }

    /// Default OFF (W1-7 done line 4): a run with no T1 flag gets `ExecOptions::default()`, the
    /// options of `Isolate::new` before the flags, with `ics_only` feedback if it writes no facts
    /// (`needed_feedback`). A T1 flag gives other options (a build with T1) or an error (a build
    /// with no T1). It sets the permit that `main` gives a T1 flag first (the one set of this
    /// test process).
    #[test]
    fn no_tier_flag_gives_the_default_options() {
        ep9_tier::set_permit(permit_of(tier_of(&["--force-tier=baseline", "x.js"])))
            .expect("the one set of this test process");
        let default = Ok(ep9_vm::ExecOptions::default());
        let lean = default.map(|d| d.feedback(ep9_vm::Feedback::ICS_ONLY));
        let facts = default.map(ep9_vm::ExecOptions::stable_facts);
        for dispatch in ep9_vm::Dispatch::ALL.iter().copied() {
            assert_eq!(exec_of(tier_of(&["x.js"]), false, dispatch), lean);
            let t0 = tier_of(&["--tier=interpreter", "x.js"]);
            assert_eq!(exec_of(t0, false, dispatch), lean);
            assert_eq!(exec_of(t0, true, dispatch), facts);
            assert_eq!(exec_of(args::Tier::default(), false, dispatch), lean);
            assert_eq!(exec_of(args::Tier::default(), true, dispatch), facts);
        }
        // `--jitless`: few records, but for a run that writes its facts.
        for (facts, mode) in [
            (false, ep9_vm::Feedback::ICS_ONLY),
            (true, ep9_vm::Feedback::FULL),
        ] {
            let exec = exec_of(
                tier_of(&["--jitless", "x.js"]),
                facts,
                ep9_vm::Dispatch::RELEASE,
            );
            assert_eq!(exec.map(|e| e.feedback_mode()), Ok(mode), "facts {facts}");
        }
        for a in [
            &["--force-tier=baseline", "x.js"][..],
            &["--tier=baseline", "x.js"][..],
        ] {
            for dispatch in ep9_vm::Dispatch::ALL.iter().copied() {
                // T1 reads the records: the sampled one of new functions, the forced one all of them.
                let sampled = a[0].starts_with("--tier");
                let modes = [sampled, false].map(|s| {
                    if s {
                        ep9_vm::Feedback::WINDOW
                    } else {
                        ep9_vm::Feedback::FULL
                    }
                });
                for (facts, mode) in [false, true].into_iter().zip(modes) {
                    let exec = exec_of(tier_of(a), facts, dispatch);
                    assert_ne!(exec, default, "{a:?}, {dispatch:?}");
                    if let Ok(exec) = exec {
                        assert_eq!(exec.feedback_mode(), mode, "{a:?}, facts {facts}");
                    }
                }
            }
        }
    }

    /// C-P1, the permit of a run (doc 13 L-P, M-R2): no tier flag gives none, a T1 flag T1 alone, and a T2 flag
    /// every producer of the build. It reads no process permit. In the jitless ep9 (the
    /// feature-matrix jitless cell) a T1 flag gives none: this fails if `ep9_tier/jit` comes
    /// back into that build by feature unification.
    #[test]
    fn the_permit_of_a_run() {
        use ep9_tier::Permit;
        assert_eq!(permit_of(args::Tier::default()), Permit::NONE);
        assert_eq!(permit_of(tier_of(&["x.js"])), Permit::NONE);
        let t0 = tier_of(&["--tier=interpreter", "x.js"]);
        assert_eq!(permit_of(t0), Permit::NONE);
        let force = permit_of(tier_of(&["--force-tier=baseline", "x.js"]));
        assert_eq!(permit_of(tier_of(&["--tier=baseline", "x.js"])), force);
        assert!(!force.allows_t2());
        for a in ["--tier=opt", "--force-tier=opt"] {
            assert_eq!(permit_of(tier_of(&[a, "x.js"])), Permit::BUILD);
        }
        #[cfg(not(feature = "jit"))]
        {
            assert_eq!(Permit::BUILD, Permit::NONE);
            assert_eq!(force, Permit::NONE);
        }
    }
}
