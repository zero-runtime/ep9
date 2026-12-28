//! `ep9 run <file>`: the runtime `ep9_rt` in the `ep9` binary (H40 stage 6).
//!
//! The command line is the one of the dev binary `ep9rt`: both call [`ep9_rt::cli`]. What `ep9 run`
//! adds:
//! - the default port: an ES module file whose default export has a `fetch` function is served on
//!   127.0.0.1 at `--port`, else at the env var `PORT`, else at 3000 (R40 MD-8);
//! - the unit loader (`--unit-dir`) and the code cache (`code_cache.rs`);
//! - native addons (`--no-addons` turns them off). The other commands of `ep9` never load one;
//! - the tier flags (`--tier`, `--force-tier=baseline`, `--tier-report`), wired through
//!   `ep9_tier` here so `ep9_rt` stays mode-blind (H40 rule 6).

use std::ffi::OsStr;
use std::process::ExitCode;

use ep9_rt::cli::{self, Front};
use ep9_rt::load::HostUnit;
use ep9_vm::ExecOptions;

use crate::args::{self, Tier};
use crate::code_cache;
use crate::run::EXIT_USAGE;

/// The JS files of the runtime as bytecode units, made at the build (`build_host_units.rs`, which
/// has the form).
static HOST_UNITS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/host_units.bin"));

/// The units of [`HOST_UNITS`].
fn host_units() -> Vec<HostUnit> {
    let mut units = Vec::new();
    let Some((&count, tail)) = HOST_UNITS.split_first_chunk::<4>() else {
        return units;
    };
    let count = u32::from_le_bytes(count) as usize;
    let Some((lengths, mut rest)) = tail.split_at_checked(count.saturating_mul(8)) else {
        return units;
    };
    units.reserve_exact(count);
    for &[a, b, c, d, e, f, g, h] in lengths.as_chunks::<8>().0 {
        let source_len = u32::from_le_bytes([a, b, c, d]) as usize;
        let len = u32::from_le_bytes([e, f, g, h]) as usize;
        let Some((bytes, next)) = rest.split_at_checked(len) else {
            break;
        };
        units.push(HostUnit { source_len, bytes });
        rest = next;
    }
    units
}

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
    if let Some(image) = crate::snapshot::image() {
        ep9_rt::set_snapshot(image);
    }
    let mut front = Front {
        program: "ep9 run",
        exec: ExecOptions::default(),
        default_port: Some(default_port(std::env::var_os("PORT").as_deref())),
        units: Some(crate::units::open_folder),
        addons: cfg!(feature = "napi"),
        extra_usage: args::TIER_USAGE,
        after_run: None,
    };
    let mut tier = Tier::default();
    let mut code_cache = code_cache::Flag::default();
    let mut opts = match cli::parse_with(&front, argv, |a, it| {
        args::parse_tier_flag(a, it, &mut tier).or_else(|| code_cache.take(a))
    }) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{}{}", cli::usage_text(&front), code_cache::USAGE);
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
        // The runtime has no flag that writes facts.
        Ok(exec) => crate::needed_feedback(exec, tier.flags.on(), false),
        Err(msg) => {
            eprintln!("{}: {msg}", front.program);
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if tier.report {
        front.after_run = Some(print_tier_report);
    }
    ep9_rt::load::set_host_units(host_units());
    code_cache::set_up(code_cache, true);
    cli::run_opts(&front, opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each JS file of the runtime has its unit in the binary, and the unit with its text is the one
    /// that a compile of the text gives, so `ep9 run` runs the same code as `ep9rt`.
    #[test]
    fn the_units_of_the_runtime_equal_a_compile() {
        fn find(dir: &std::path::Path, texts: &mut Vec<(String, bool)>) {
            for entry in std::fs::read_dir(dir).expect("a source folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    find(&path, texts);
                } else if path.extension().is_some_and(|e| e == "js" || e == "mjs")
                    && dir.ends_with("lib")
                {
                    let module = path.extension().is_some_and(|e| e == "mjs");
                    texts.push((std::fs::read_to_string(&path).expect("UTF-8"), module));
                }
            }
        }
        let mut texts = Vec::new();
        let rt = concat!(env!("CARGO_MANIFEST_DIR"), "/../ep9_rt/src");
        find(rt.as_ref(), &mut texts);
        assert!(texts.len() >= 19, "{} files", texts.len());
        assert!(texts.iter().any(|(_, module)| *module));
        let units = host_units();
        assert_eq!(units.len(), texts.len());
        let size: usize = units.iter().map(|u| 8 + u.bytes.len()).sum();
        assert_eq!(4 + size, HOST_UNITS.len(), "no byte is left over");
        for (text, module) in &texts {
            let want = if *module {
                let (source, options) = (ep9_frontend::SourceOpts::module(), Default::default());
                ep9_frontend::compile(text, source, options)
            } else {
                let strict = ep9_frontend::Strictness::Strict;
                ep9_frontend::compile_script_with_completion(text, strict)
            };
            let want = want.expect("compiles");
            let same = units.iter().any(|u| {
                let mut unit = ep9_bytecode::decode_unit(u.bytes).expect("decodes");
                assert!(unit.source.is_none());
                unit.source = Some(text.as_str().into());
                u.source_len == text.len() && ep9_bytecode::verify(unit).is_ok_and(|v| v == want)
            });
            assert!(same, "{}", &text[..text.len().min(80)]);
        }
    }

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
