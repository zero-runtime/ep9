//! The `ep9` binary: run, repl, eval, check, snapshot build, test262 host, Fuzzilli REPRL and
//! the JSC-shell API, with the flags `--jitless`, `--unit` and `--profile-out`.
//!
//! M0 (week 3): `ep9 <file.js>` and `ep9 -e <code>` run one script through the whole engine.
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
//! Only the `reprl` module may opt out of the lint below: the Fuzzilli REPRL mode needs raw
//! fds, shared memory and exported sancov callbacks. A crate-level `forbid` cannot be relaxed
//! for one module, so the crate uses `deny` and `reprl` alone has the `allow`.
#![deny(unsafe_code)]

mod args;
#[allow(unsafe_code)]
mod reprl;
mod run;

use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (opts, tier) = match args::parse(&argv) {
        Ok(args::Command::Run(opts, tier)) => (opts, tier),
        Ok(args::Command::Version) => {
            print!("{}", args::version_text());
            // P0-BUILDID: the freshness line of build.rs ("commit <sha> clean|dirty", or
            // "commit unknown") on stderr; stdout keeps the two lines its readers parse.
            eprintln!("ep9 build: {}", env!("EP9_FRESHNESS"));
            return ExitCode::SUCCESS;
        }
        Ok(args::Command::Help) => {
            print!("{}{}", args::USAGE, args::TIER_USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(args::Command::Reprl) => return ExitCode::from(reprl::main()),
        Err(msg) => {
            eprintln!("ep9: {msg}\n\n{}{}", args::USAGE, args::TIER_USAGE);
            return ExitCode::from(2);
        }
    };
    match exec_of(tier) {
        Ok(exec) => run::set_exec(exec),
        Err(msg) => {
            eprintln!("ep9: {msg}");
            return ExitCode::from(run::EXIT_USAGE);
        }
    }
    let status = run::main(opts);
    if tier.report {
        eprintln!("ep9: {}", ep9_tier::report());
    }
    ExitCode::from(status)
}

/// The execution options of a run with the T1 flags `tier` (W1-7): no flag gives the preset's
/// own options, as `Isolate::new` used; a flag this build cannot run is an error (M-R6), never
/// a silent T0 run.
fn exec_of(tier: args::Tier) -> Result<ep9_vm::ExecOptions, &'static str> {
    ep9_tier::exec_options(ep9_vm::ExecOptions::default().preset(), tier.flags)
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
    /// options of `Isolate::new` before the flags. A T1 flag gives other options (a build with
    /// T1) or an error (a build with no T1).
    #[test]
    fn no_tier_flag_gives_the_default_options() {
        let default = Ok(ep9_vm::ExecOptions::default());
        assert_eq!(exec_of(tier_of(&["x.js"])), default);
        assert_eq!(exec_of(args::Tier::default()), default);
        for a in [
            &["--force-tier=baseline", "x.js"][..],
            &["--tier=baseline", "x.js"][..],
        ] {
            assert_ne!(exec_of(tier_of(a)), default, "{a:?}");
        }
    }
}
