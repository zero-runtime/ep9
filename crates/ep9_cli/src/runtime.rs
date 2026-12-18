//! `ep9 run <file>`: the runtime `ep9_rt` in the `ep9` binary (H40 stage 6).
//!
//! The command line is the one of the dev binary `ep9rt`: both call [`ep9_rt::cli`]. What `ep9 run`
//! adds:
//! - the default port: an ES module file whose default export has a `fetch` function is served on
//!   127.0.0.1 at `--port`, else at the env var `PORT`, else at 3000 (R40 MD-8);
//! - the unit loader (`--unit-dir`);
//! - the T1 flags (`--tier=baseline`, `--force-tier=baseline`, `--tier-report`), wired through
//!   `ep9_tier` here so `ep9_rt` stays mode-blind (H40 rule 6).

use std::ffi::OsStr;
use std::process::ExitCode;

use ep9_rt::cli::{self, Front};
use ep9_vm::ExecOptions;

use crate::args::{self, Tier};
use crate::run::EXIT_USAGE;

/// The port with no `--port` and no `PORT`.
const PORT: u16 = 3000;

/// The port of a run with no `--port`; `env` is the env var `PORT`. ASCII white space at its ends
/// does not count (cmd.exe keeps the space of `set PORT=8080 && ep9 run app.mjs`; node takes it
/// too). A value that is not a whole number from 0 to 65535 counts as not set, so a `PORT` for
/// another program stops no run.
fn default_port(env: Option<&OsStr>) -> u16 {
    env.and_then(OsStr::to_str)
        .map(str::trim_ascii)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(PORT)
}

/// Prints the T1 diagnostic report to stderr at exit (`--tier-report`), matching `main.rs` and
/// keeping `ep9_tier::report()` as the last line. Uses fallible writes so a disconnected stderr
/// pipe cannot panic in the shutdown hook and override the program's exit status.
fn print_tier_report() {
    use std::io::Write as _;

    let mut err = std::io::stderr().lock();
    for line in [ep9_tier::steps_line(), ep9_tier::calls_line()]
        .into_iter()
        .flatten()
    {
        if writeln!(err, "ep9: {line}").is_err() {
            return;
        }
    }
    for line in ep9_tier::detail_lines() {
        if writeln!(err, "ep9: {line}").is_err() {
            return;
        }
    }
    let _ = writeln!(err, "ep9: {}", ep9_tier::report());
}

/// `ep9 run <argv>`. A program that ran ends the process ([`cli::run_opts`]).
pub fn main(argv: &[String]) -> ExitCode {
    let mut front = Front {
        program: "ep9 run",
        exec: ExecOptions::default(),
        default_port: Some(default_port(std::env::var_os("PORT").as_deref())),
        units: Some(crate::units::open_folder),
        extra_usage: args::TIER_USAGE,
        after_run: None,
    };
    let mut tier = Tier::default();
    let mut opts = match cli::parse_with(&front, argv, |a, it| {
        args::parse_tier_flag(a, it, &mut tier)
    }) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{}", cli::usage_text(&front));
            return ExitCode::SUCCESS;
        }
        Err(msg) => {
            eprintln!("{}: {msg}\n{}", front.program, cli::usage_text(&front));
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if let Err(msg) = args::check_tier(tier) {
        eprintln!("{}: {msg}\n{}", front.program, cli::usage_text(&front));
        return ExitCode::from(EXIT_USAGE);
    }
    // The process permit (doc 13 L-P), once, before the first isolate: T1 only with a T1 flag.
    let permit = if tier.flags.on() {
        ep9_tier::Permit::BUILD
    } else {
        ep9_tier::Permit::NONE
    };
    if let Err(msg) = ep9_tier::set_permit(permit) {
        eprintln!("{}: {msg}", front.program);
        return ExitCode::from(EXIT_USAGE);
    }
    opts.exec = match ep9_tier::exec_options_for(
        ExecOptions::default().preset(),
        tier.flags,
        opts.dispatch,
    ) {
        Ok(exec) => exec,
        Err(msg) => {
            eprintln!("{}: {msg}", front.program);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if tier.report {
        front.after_run = Some(print_tier_report);
    }
    cli::run_opts(&front, opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_port() {
        assert_eq!(default_port(None), 3000);
        for bad in [
            "", " ", "x", "8080x", "80 80", "65536", "+1", "-1", "1.5", "0x50",
        ] {
            assert_eq!(default_port(Some(OsStr::new(bad))), 3000, "{bad:?}");
        }
        for (v, want) in [
            ("0", 0),
            ("8080", 8080),
            ("65535", 65535),
            ("8080 ", 8080),
            (" 0\r\n", 0),
        ] {
            assert_eq!(default_port(Some(OsStr::new(v))), want, "{v:?}");
        }
    }
}
