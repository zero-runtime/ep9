//! `ep9-test262`: the test262 runner.
//!
//! Commands:
//! - `index`: the test262 front-matter indexer (JSON).
//! - `parse`: the parse-only runner through `ep9_frontend`, checked against
//!   `expectations/test262-parse.<target-triple>.txt`.
//! - `exec`: the execution runner (engine end to end, worker processes), checked against
//!   `expectations/test262.<target-triple>.jit.txt` (decision NAMING).
//! - `exec-worker`, `parse-worker`: internal; one worker process of `exec` or `parse`.
//!
//! Default paths are relative to the ep9 repo root (found at build time), so `cargo run` works
//! from any directory. Paths given as flags are used as given.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ep9_frontend::LazyEval;

mod agent;
mod exec;
mod expect;
mod frontmatter;
mod index;
mod json;
mod lazy;
mod parse;
mod pool;
mod provenance;
mod suite;

/// The target triple this binary was built for (from build.rs).
const TRIPLE: &str = env!("EP9_TARGET_TRIPLE");

/// [`usage_text`] adds the lines of `--lazy-eval`.
const USAGE: &str = "\
usage: ep9-test262 <command> [flags]

commands:
  index   Write the front matter of every test under test/ as JSON.
          --test262 <dir>   test262 checkout (default: <repo>/third_party/test262)
          --out <file>      write here instead of stdout
          --threads <n>     worker threads (default: all CPUs)
  parse   Parse every test under test/{language,built-ins,annexB,intl402} with ep9_frontend.
          Exit 0 if the failures equal the expectation file, 1 if not, 2 on errors.
          --test262 <dir>   test262 checkout (default: <repo>/third_party/test262)
          --expect <file>   expectation file (default: <repo>/expectations/test262-parse.<triple>.txt)
          --update-expectations   write the current failures to the expectation file
          --json <file>     also write a JSON summary
          --threads <n>     worker threads (default: all CPUs)
          --strict-by <prefix|opts>  strict runs: source prefix (default) or SourceOpts
          --verbose         print every failure
          [<path prefix>...] only tests whose path starts with one of these (e.g. test/annexB)
  exec    Run every test under test/ through the engine (fresh isolate per run, harness
          prelude, flags, negative phases) in worker processes.
          Exit 0 if the failures equal the expectation file, 1 if not, 2 on errors (an
          infrastructure error, panic, timeout or worker crash, is always exit 2).
          --test262 <dir>   test262 checkout (default: <repo>/third_party/test262)
          --expect <file>   expectation file (default: <repo>/expectations/test262.<triple>.jit.txt)
          --update-expectations   write the current failures to the expectation file
          --json <file>     also write a JSON summary with every failure
          --threads <n>     worker processes (default: all CPUs)
          --timeout <s>     per-run soft timeout in seconds (default 20)
          --gc-stress <n>   collect before every n-th allocation and verify the heap (default 0)
          --skip-list <file>  with --gc-stress only: neither run nor count the listed tests
                            (one path per line, as in an expectation file); prints the count
          --feedback-threshold <n>  calls before a function gets a feedback vector (default 8;
                            0 = at the first call, 4294967295 = never)
          --preset <name>   preset of every isolate: jit or jitless (default: this build's;
                            jit with the default `jit` feature; jit needs that feature)
          --feedback <mode>  type-feedback mode of every isolate: full or ics_only (default:
                            the default of the preset: full for jit, ics_only for jitless;
                            with --tier baseline: window, the mode of the library)
          --force-tier baseline  each function of every isolate gets T1 code at its first
                            call (the jit preset of a build with T1; a T1 self-check runs first;
                            not with --update-expectations)
          --tier baseline   the sampled T1 tier in every isolate, as `ep9 --tier=baseline`: hot
                            functions get T1 code (needs what --force-tier needs)
          --force-tier opt, --tier opt  the same with T2, as `ep9 --force-tier=opt` (each function
                            gets T2 code after its first run) and `ep9 --tier=opt`
          --causes <n>      failure causes in the report (default 20)
          --progress        print progress to stderr
          --verbose         print every failure
          [<path prefix>...] only tests whose path starts with one of these
";

fn repo_root() -> PathBuf {
    // tools/test262 -> repo root
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::canonicalize(&root).unwrap_or(root)
}

fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("ep9-test262: {msg}\n\n{}", usage_text());
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        return usage_error("missing command");
    };
    let rest: Vec<String> = args.collect();
    match command.as_str() {
        "index" => match parse_index_args(&rest) {
            Ok(opts) => index::run(&opts),
            Err(e) => usage_error(&e),
        },
        "parse" => match parse_parse_args(&rest) {
            Ok(opts) => parse::run(&opts),
            Err(e) => usage_error(&e),
        },
        "exec" => match parse_exec_args(&rest) {
            Ok((opts, tier)) => match tier_self_check(&opts, tier) {
                Ok(()) => exec::run(&opts, tier),
                Err(e) => {
                    eprintln!("ep9-test262: {e}");
                    ExitCode::from(2)
                }
            },
            Err(e) => usage_error(&e),
        },
        // A worker whose self-check fails exits 2 before it reads a test: the coordinator sees
        // a worker crash, an infrastructure error, never a pass.
        "exec-worker" => match parse_worker_args(&rest) {
            Ok((opts, tier)) if tier.on() => {
                match t1_self_check(opts.exec, tier, opts.feedback_threshold) {
                    Ok(_) => exec::worker(opts, tier),
                    Err(e) => {
                        eprintln!("ep9-test262 exec-worker: {e}");
                        ExitCode::from(2)
                    }
                }
            }
            Ok((opts, tier)) => exec::worker(opts, tier),
            Err(e) => usage_error(&e),
        },
        "parse-worker" => match parse_parse_worker_args(&rest) {
            Ok(opts) => parse::worker(opts),
            Err(e) => usage_error(&e),
        },
        "-h" | "--help" | "help" => {
            print!("{}", usage_text());
            ExitCode::SUCCESS
        }
        other => usage_error(&format!("unknown command {other:?}")),
    }
}

/// Take the value of a `--flag <value>` pair.
fn value<'a>(flag: &str, it: &mut impl Iterator<Item = &'a String>) -> Result<&'a String, String> {
    it.next().ok_or_else(|| format!("{flag} needs a value"))
}

fn threads(v: &str) -> Result<usize, String> {
    v.parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("bad --threads value {v:?}"))
}

fn parse_index_args(args: &[String]) -> Result<index::Options, String> {
    let mut opts = index::Options {
        test262: repo_root().join("third_party/test262"),
        out: None,
        threads: default_threads(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--test262" => opts.test262 = PathBuf::from(value(arg, &mut it)?),
            "--out" => opts.out = Some(PathBuf::from(value(arg, &mut it)?)),
            "--threads" => opts.threads = threads(value(arg, &mut it)?)?,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(opts)
}

fn parse_parse_args(args: &[String]) -> Result<parse::Options, String> {
    let mut opts = parse::Options {
        test262: repo_root().join("third_party/test262"),
        expect: repo_root().join(format!("expectations/test262-parse.{TRIPLE}.txt")),
        update: false,
        json: None,
        threads: default_threads(),
        strict_by: parse::StrictBy::Prefix,
        verbose: false,
        filters: Vec::new(),
        triple: TRIPLE,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--test262" => opts.test262 = PathBuf::from(value(arg, &mut it)?),
            "--expect" => opts.expect = PathBuf::from(value(arg, &mut it)?),
            "--update-expectations" => opts.update = true,
            "--json" => opts.json = Some(PathBuf::from(value(arg, &mut it)?)),
            "--threads" => opts.threads = threads(value(arg, &mut it)?)?,
            "--strict-by" => opts.strict_by = strict_by(value(arg, &mut it)?)?,
            "--verbose" => opts.verbose = true,
            other if other.starts_with("--") => return Err(format!("unknown flag {other:?}")),
            prefix => opts
                .filters
                .push(prefix.trim_start_matches("./").to_string()),
        }
    }
    Ok(opts)
}

fn strict_by(v: &str) -> Result<parse::StrictBy, String> {
    parse::StrictBy::from_name(v).ok_or_else(|| format!("bad --strict-by value {v:?}"))
}

/// The flags of `parse-worker` (the parent passes `--test262` and `--strict-by`).
fn parse_parse_worker_args(args: &[String]) -> Result<parse::WorkerOptions, String> {
    let mut opts = parse::WorkerOptions {
        test262: repo_root().join("third_party/test262"),
        strict_by: parse::StrictBy::Prefix,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--test262" => opts.test262 = PathBuf::from(value(arg, &mut it)?),
            "--strict-by" => opts.strict_by = strict_by(value(arg, &mut it)?)?,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(opts)
}

fn seconds(v: &str) -> Result<std::time::Duration, String> {
    v.parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0 && *s <= 3600.0)
        .map(std::time::Duration::from_secs_f64)
        .ok_or_else(|| format!("bad --timeout value {v:?}"))
}

fn count(flag: &str, v: &str) -> Result<u32, String> {
    v.parse::<u32>()
        .map_err(|_| format!("bad {flag} value {v:?}"))
}

/// A `--preset` value: `jit` or `jitless` (ep9_vm `Preset`, C-23), one this build runs (M-R6:
/// the jit preset needs the `jit` feature; never a silent downgrade; M5-P0-ORCH-10).
fn preset(v: &str) -> Result<ep9_vm::Preset, String> {
    // The hybrid preset is for units, and this tool makes none.
    let p = ep9_vm::Preset::from_name(v)
        .filter(|&p| p != ep9_vm::Preset::HYBRID)
        .ok_or_else(|| format!("bad --preset value {v:?} (jit or jitless)"))?;
    if !p.available() {
        return Err(format!(
            "--preset {v}: this build cannot run it (the jit preset needs the jit feature)"
        ));
    }
    Ok(p)
}

/// The feedback mode of a run: `--feedback` if given, else the one that the library uses: `window`
/// with the sampled tier (`ep9_tier::exec_options`), and else the default of the preset. `window`
/// needs the sampled tier (`tier.t1 && !tier.force`), matching `Isolate::new_with`.
fn feedback_of(
    preset: ep9_vm::Preset,
    tier: ep9_tier::TierFlags,
    given: Option<ep9_vm::Feedback>,
) -> Result<ep9_vm::Feedback, String> {
    let sampled = tier.t1 && !tier.force;
    let mode = given.unwrap_or_else(|| {
        if sampled {
            ep9_vm::Feedback::WINDOW
        } else {
            exec::preset_options(preset).feedback_mode()
        }
    });
    if mode == ep9_vm::Feedback::WINDOW && !sampled {
        return Err(
            "--feedback window needs the sampled tier (--tier baseline without --force-tier)"
                .into(),
        );
    }
    Ok(mode)
}

/// A `--feedback` value: `full`, `ics_only`, or for the sampled tier `window` (ep9_vm `Feedback`, C-23).
fn feedback(v: &str) -> Result<ep9_vm::Feedback, String> {
    ep9_vm::Feedback::from_name(v)
        .ok_or_else(|| format!("bad --feedback value {v:?} (full, ics_only or window)"))
}

/// A `--force-tier` or `--tier` value: `baseline` (T1) or `opt` (T2). It gives `tier.opt`; the flag is on.
fn tier_value(flag: &str, v: &str, tier: &mut ep9_tier::TierFlags) -> Result<bool, String> {
    if !matches!(v, "baseline" | "opt") {
        return Err(format!("bad {flag} value {v:?} (baseline or opt)"));
    }
    tier.opt |= v == "opt";
    Ok(true)
}

/// The T1 permit of this process (doc 13 L-P): the first run with a T1 flag sets it
/// (`Permit::BUILD`), before any isolate of the process (the coordinator and each worker
/// process). An error if something read the permit first.
fn t1_permit() -> Result<(), String> {
    static SET: std::sync::OnceLock<Result<(), &'static str>> = std::sync::OnceLock::new();
    (*SET.get_or_init(|| ep9_tier::set_permit(ep9_tier::Permit::BUILD)))
        .map_err(|e| format!("tier baseline: {e}"))
}

/// The options of a run with the T1 flags `tier`: `ep9_tier::exec_options` of the preset, with
/// the feedback mode `feedback`. An error if the build or the preset has no T1. It sets the
/// process permit first ([`t1_permit`]).
fn tier_exec(
    preset: ep9_vm::Preset,
    feedback: ep9_vm::Feedback,
    tier: ep9_tier::TierFlags,
) -> Result<ep9_vm::ExecOptions, String> {
    t1_permit()?;
    ep9_tier::exec_options(preset, tier)
        .map(|e| e.feedback(feedback))
        .map_err(|e| format!("tier baseline: {e}"))
}

/// The self-check program of the forced tier. 2 calls end long before the first budget poll, so the
/// sampled tier gives it no code: a forced tier that became the sampled one fails the check.
const FORCED_CHECK: &str = "function f(x) { return x + 1; } f(1); f(2);";
/// The one of the forced T2: its functions need the records of a run first.
const FORCED_OPT_CHECK: &str = "function f(x) { return x + 1; } f(1); f(2); f(3); f(4);";
/// The self-check program of the sampled tier: more than 1,000,000 budget units, 100 polls. The 3 loops
/// make its code pay in both forms (`ep9_tier/src/choose.rs`), also on the match loop of a debug build.
const SAMPLED_CHECK: &str = "function f(n) { let s = 0;
    for (let i = 0; i < n; i++) for (let j = 0; j < 8; j++) for (let k = 0; k < 8; k++) s = (s + i * j + k) & 1023;
    return s; }
    for (let k = 0; k < 2000; k++) f(8);";

/// The T1 self-check of a run with a T1 flag (W1-7): one isolate with `exec` and the feedback
/// threshold of the run runs the program of the asked tier (`force`: the forced one), and the tier
/// must give it T1 code. Gives the number of functions that got code. A run whose tier compiles
/// nothing would compare T0 results and pass for the wrong reason, so 0 is an error (`exec::run`
/// also counts the code of a whole run). It runs on its own thread with a 64 MiB stack (the main
/// thread of a Windows process has 1 MiB) and a time guard of [`SELF_CHECK_GUARD`].
fn t1_self_check(
    exec: ep9_vm::ExecOptions,
    tier: ep9_tier::TierFlags,
    threshold: u32,
) -> Result<u64, String> {
    let check = move || -> Result<u64, String> {
        let before = exec::compiled(tier);
        let mut iso = ep9_vm::Isolate::new_with(exec::isolate_config(0, threshold), exec)
            .map_err(|e| format!("the T1 self-check cannot create an isolate: {e}"))?;
        let src = match (tier.force, tier.opt) {
            (true, true) => FORCED_OPT_CHECK,
            (true, false) => FORCED_CHECK,
            (false, _) => SAMPLED_CHECK,
        };
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .map_err(|e| format!("the T1 self-check does not compile: {e}"))?;
        iso.with_cx(|cx| cx.run_script(unit, "t1-self-check.js").map(|_| ()))
            .map_err(|e| format!("the T1 self-check threw: {}", e.message))?;
        match exec::compiled(tier) - before {
            0 => Err("the tier compiled nothing (the T1 self-check)".into()),
            n => Ok(n),
        }
    };
    guarded(check, SELF_CHECK_GUARD)
}

/// The time guard of the T1 self-check. A worker also has the parent's hard timeout, but the
/// parent runs its own self-check before any worker starts, and only this guard stops it.
const SELF_CHECK_GUARD: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs the self-check body `f` on its own thread with a 64 MiB stack and waits at most
/// `limit` for its result. With no result by then, the error starts with "time guard"; the
/// caller exits 2, and the exit ends the thread.
fn guarded<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
    limit: std::time::Duration,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ep9-test262-t1-check".into())
        .stack_size(64 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| format!("the T1 self-check cannot start its thread: {e}"))?;
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(format!(
            "time guard: the T1 self-check gave no result after {limit:?}"
        )),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err("the T1 self-check panicked".into())
        }
    }
}

/// The coordinator's T1 self-check of `exec` with a T1 flag (none without one).
fn tier_self_check(opts: &exec::Options, tier: ep9_tier::TierFlags) -> Result<(), String> {
    if tier.on() {
        let exec = tier_exec(opts.preset, opts.feedback, tier)?;
        t1_self_check(exec, tier, opts.feedback_threshold)?;
    }
    Ok(())
}

fn parse_exec_args(args: &[String]) -> Result<(exec::Options, ep9_tier::TierFlags), String> {
    let mut opts = exec::Options {
        test262: repo_root().join("third_party/test262"),
        expect: repo_root().join(format!("expectations/test262.{TRIPLE}.jit.txt")),
        update: false,
        json: None,
        threads: default_threads(),
        timeout: std::time::Duration::from_secs(20),
        gc_stress: 0,
        skip_list: None,
        feedback_threshold: ep9_vm::IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD,
        preset: ep9_vm::ExecOptions::default().preset(),
        feedback: ep9_vm::ExecOptions::default().feedback_mode(),
        verbose: false,
        progress: false,
        causes: 20,
        filters: Vec::new(),
        triple: TRIPLE,
        lazy_eval: LazyEval::DEFAULT,
        lazy_files: LazyEval::FILES,
    };
    let mut it = args.iter();
    let mut feedback_given = None;
    let mut tier = ep9_tier::TierFlags::OFF;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--test262" => opts.test262 = PathBuf::from(value(arg, &mut it)?),
            "--expect" => opts.expect = PathBuf::from(value(arg, &mut it)?),
            "--update-expectations" => opts.update = true,
            "--json" => opts.json = Some(PathBuf::from(value(arg, &mut it)?)),
            "--threads" => opts.threads = threads(value(arg, &mut it)?)?,
            "--timeout" => opts.timeout = seconds(value(arg, &mut it)?)?,
            "--gc-stress" => opts.gc_stress = count(arg, value(arg, &mut it)?)?,
            "--skip-list" => opts.skip_list = Some(PathBuf::from(value(arg, &mut it)?)),
            "--feedback-threshold" => opts.feedback_threshold = count(arg, value(arg, &mut it)?)?,
            "--preset" => opts.preset = preset(value(arg, &mut it)?)?,
            "--feedback" => feedback_given = Some(feedback(value(arg, &mut it)?)?),
            "--causes" => opts.causes = count(arg, value(arg, &mut it)?)? as usize,
            "--force-tier" => tier.force = tier_value(arg, value(arg, &mut it)?, &mut tier)?,
            "--tier" => tier.t1 = tier_value(arg, value(arg, &mut it)?, &mut tier)?,
            "--lazy-eval" => opts.lazy_eval = lazy_mode(arg, value(arg, &mut it)?)?,
            "--lazy-files" => opts.lazy_files = lazy_mode(arg, value(arg, &mut it)?)?,
            "--verbose" => opts.verbose = true,
            "--progress" => opts.progress = true,
            other if other.starts_with("--") => return Err(format!("unknown flag {other:?}")),
            prefix => opts
                .filters
                .push(prefix.trim_start_matches("./").to_string()),
        }
    }
    opts.feedback = feedback_of(opts.preset, tier, feedback_given)?;
    if opts.skip_list.is_some() {
        // The list names the tests that only GC-stress makes too slow; a normal run skips
        // nothing.
        if opts.gc_stress == 0 {
            return Err("--skip-list needs --gc-stress".into());
        }
        if opts.update {
            return Err("--skip-list and --update-expectations do not go together".into());
        }
    }
    if tier.on() {
        // The expectation file is the gate of T0 (its header names no tier): a run with a T1
        // flag must not write its failures there.
        if opts.update {
            return Err("a T1 flag and --update-expectations do not go together".into());
        }
        tier_exec(opts.preset, opts.feedback, tier)?;
    }
    Ok((opts, tier))
}

/// The usage text: [`USAGE`] with the lines of `exec --lazy-eval` before those of `--causes`.
/// They name the default from [`LazyEval::DEFAULT`], never by hand.
fn usage_text() -> String {
    let lazy = format!(
        "          --lazy-eval <mode>  eval code compiles its inner functions at their first call:
                            off, on (eval code of {} KiB or more whose top level makes no
                            call) or force (all eval code and Function() bodies); default: {}
          --lazy-files <mode> the same for the tests and the harness files; default: {}
",
        LazyEval::MIN_TEXT / 1024,
        LazyEval::DEFAULT.name(),
        LazyEval::FILES.name()
    );
    let before = "          --causes ";
    USAGE.replacen(before, &format!("{lazy}{before}"), 1)
}

fn lazy_mode(flag: &str, v: &str) -> Result<LazyEval, String> {
    LazyEval::from_name(v).ok_or_else(|| format!("bad {flag} value {v:?} (one of: off, on, force)"))
}

fn parse_worker_args(
    args: &[String],
) -> Result<(exec::WorkerOptions, ep9_tier::TierFlags), String> {
    let mut opts = exec::WorkerOptions {
        test262: repo_root().join("third_party/test262"),
        timeout: std::time::Duration::from_secs(20),
        gc_stress: 0,
        feedback_threshold: ep9_vm::IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD,
        exec: ep9_vm::ExecOptions::default(),
        lazy_eval: LazyEval::DEFAULT,
        lazy_files: LazyEval::FILES,
    };
    let mut it = args.iter();
    let mut preset_given = opts.exec.preset();
    let mut feedback_given = None;
    let mut tier = ep9_tier::TierFlags::OFF;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--test262" => opts.test262 = PathBuf::from(value(arg, &mut it)?),
            "--timeout" => {
                let ms = value(arg, &mut it)?;
                let ms = ms
                    .parse::<u64>()
                    .ok()
                    .filter(|m| *m > 0)
                    .ok_or_else(|| format!("bad --timeout value {ms:?} (milliseconds)"))?;
                opts.timeout = std::time::Duration::from_millis(ms);
            }
            "--gc-stress" => opts.gc_stress = count(arg, value(arg, &mut it)?)?,
            "--feedback-threshold" => opts.feedback_threshold = count(arg, value(arg, &mut it)?)?,
            "--preset" => preset_given = preset(value(arg, &mut it)?)?,
            "--feedback" => feedback_given = Some(feedback(value(arg, &mut it)?)?),
            "--force-tier" => tier.force = tier_value(arg, value(arg, &mut it)?, &mut tier)?,
            "--tier" => tier.t1 = tier_value(arg, value(arg, &mut it)?, &mut tier)?,
            "--lazy-eval" => opts.lazy_eval = lazy_mode(arg, value(arg, &mut it)?)?,
            "--lazy-files" => opts.lazy_files = lazy_mode(arg, value(arg, &mut it)?)?,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let feedback = feedback_of(preset_given, tier, feedback_given)?;
    opts.exec = if tier.on() {
        tier_exec(preset_given, feedback, tier)?
    } else {
        exec::preset_options(preset_given).feedback(feedback)
    };
    // Only the lazy hooks compile the functions that a file leaves out.
    if opts.lazy_eval == LazyEval::Off {
        opts.lazy_files = LazyEval::Off;
    }
    Ok((opts, tier))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(ToString::to_string).collect()
    }

    /// The options of `exec` with no T1 flag in the result (`force_tier_args` reads the flag).
    fn parse_exec_args(args: &[String]) -> Result<exec::Options, String> {
        super::parse_exec_args(args).map(|(o, _)| o)
    }

    /// The options of `exec-worker` with no T1 flag in the result.
    fn parse_worker_args(args: &[String]) -> Result<exec::WorkerOptions, String> {
        super::parse_worker_args(args).map(|(o, _)| o)
    }

    /// `--force-tier baseline` (W1-7, T-R1) and `--tier baseline` for the parent and its workers:
    /// another value, a missing value and the jitless preset are usage errors; with no flag the
    /// tier is OFF and the worker options are the preset's own; the worker options with a flag are
    /// `ep9_tier::exec_options` with the feedback mode (the setter keeps the hooks).
    #[test]
    fn tier_args() {
        use ep9_tier::TierFlags;
        use ep9_vm::{ExecOptions, Feedback, Preset};
        let flags = |t1: bool| TierFlags {
            t1,
            force: !t1,
            ..TierFlags::OFF
        };
        let cases = [("--force-tier", flags(false)), ("--tier", flags(true))];
        for (flag, _) in cases {
            for args in [
                &[flag, "maglev"][..],
                &[flag][..],
                &["--preset", "jitless", flag, "baseline"][..],
                &[flag, "baseline", "--preset", "jitless"][..],
            ] {
                assert!(super::parse_exec_args(&strings(args)).is_err(), "{args:?}");
                assert!(
                    super::parse_worker_args(&strings(args)).is_err(),
                    "{args:?}"
                );
            }
            // A run with a T1 flag does not write the T0 expectation file (in every build).
            for args in [
                &[flag, "baseline", "--update-expectations"][..],
                &["--update-expectations", flag, "baseline"][..],
            ] {
                assert!(super::parse_exec_args(&strings(args)).is_err(), "{args:?}");
            }
        }
        assert!(super::parse_exec_args(&strings(&["--update-expectations"])).is_ok());
        let (_, t) = super::parse_exec_args(&[]).unwrap();
        assert_eq!(t, TierFlags::OFF);
        let (w, t) = super::parse_worker_args(&[]).unwrap();
        assert_eq!((w.exec, t), (ExecOptions::default(), TierFlags::OFF));
        super::t1_permit().expect("the T1 permit of the test process");
        for (flag, tier) in cases {
            match ep9_tier::exec_options(Preset::JIT, tier) {
                Ok(want) => {
                    let (o, t) = super::parse_exec_args(&strings(&[flag, "baseline"])).unwrap();
                    assert_eq!(
                        (o.preset, o.feedback, t),
                        (Preset::JIT, want.feedback_mode(), tier)
                    );
                    // The mode of the library: `window` with the sampled tier only.
                    let window = o.feedback == Feedback::WINDOW;
                    assert_eq!(window, tier.t1, "{flag}");
                    let (w, _) = super::parse_worker_args(&strings(&[flag, "baseline"])).unwrap();
                    assert_eq!(w.exec, want);
                    let args = [flag, "baseline", "--feedback", "ics_only"];
                    let (w, t) = super::parse_worker_args(&strings(&args)).unwrap();
                    assert_eq!(t, tier);
                    assert_eq!(w.exec, want.feedback(Feedback::ICS_ONLY));
                    assert_ne!(w.exec, ExecOptions::jit().feedback(Feedback::ICS_ONLY));
                }
                Err(_) => {
                    // No T1 in this build: the flag is a usage error (M-R6).
                    let args = strings(&[flag, "baseline"]);
                    assert!(super::parse_exec_args(&args).is_err());
                    assert!(super::parse_worker_args(&args).is_err());
                }
            }
        }
    }

    /// The T1 self-check (T-R2): the forced and the sampled tier give T1 code (1 or more
    /// functions), each for its own program. It fails when the run would have no T1 code of the
    /// asked kind: the jit preset with no hooks, the sampled tier in place of the forced one, and the
    /// sampled tier with a feedback threshold that no function reaches. The body runs on a worker
    /// thread with a 60 s guard.
    #[cfg(all(
        feature = "jit",
        any(
            all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
            all(windows, target_arch = "x86_64")
        )
    ))]
    #[test]
    fn t1_self_check_compiles() {
        use ep9_vm::{ExecOptions, Feedback, Preset};
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let flags = |force: bool| ep9_tier::TierFlags {
                t1: !force,
                force,
                ..ep9_tier::TierFlags::OFF
            };
            let exec = |force: bool| {
                tier_exec(Preset::JIT, Feedback::FULL, flags(force)).expect("a build with T1")
            };
            let default = ep9_vm::IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
            let good = [
                t1_self_check(exec(true), flags(true), default),
                t1_self_check(exec(true), flags(true), u32::MAX),
                t1_self_check(exec(false), flags(false), default),
                t1_self_check(exec(false), flags(false), 0),
            ];
            let bad = [
                t1_self_check(ExecOptions::jit(), flags(true), 0),
                t1_self_check(ExecOptions::jit(), flags(false), 0),
                t1_self_check(exec(false), flags(true), 0),
                t1_self_check(exec(false), flags(false), u32::MAX),
            ];
            let _ = tx.send((good, bad));
        });
        let (good, bad) = rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("time guard: no result after 60 s ({e})"));
        for (i, t) in good.iter().enumerate() {
            assert!(t.as_ref().is_ok_and(|&n| n >= 1), "good {i}: {good:?}");
        }
        for (i, t) in bad.iter().enumerate() {
            let nothing = t.as_ref().is_err_and(|e| e.contains("nothing"));
            assert!(nothing, "bad {i}: {bad:?}");
        }
    }

    /// The self-check's time guard: a body with a result in time gives it; a body with no
    /// result in time gives the "time guard" error, and the wait ends long before the body.
    #[test]
    fn self_check_has_a_time_guard() {
        use std::time::{Duration, Instant};
        assert_eq!(guarded(|| Ok(7u64), Duration::from_secs(60)), Ok(7));
        let started = Instant::now();
        let slow = guarded(
            || {
                std::thread::sleep(Duration::from_secs(30));
                Ok(1u64)
            },
            Duration::from_millis(100),
        );
        assert!(
            slow.as_ref().is_err_and(|e| e.starts_with("time guard")),
            "{slow:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn skip_list_only_with_gc_stress() {
        let exec = |a: &[&str]| parse_exec_args(&strings(a));
        assert!(exec(&["--skip-list", "skip.txt"]).is_err());
        assert!(exec(&["--gc-stress", "0", "--skip-list", "skip.txt"]).is_err());
        assert!(
            exec(&[
                "--gc-stress",
                "1",
                "--skip-list",
                "skip.txt",
                "--update-expectations"
            ])
            .is_err()
        );
        let o = exec(&["--gc-stress", "1", "--skip-list", "skip.txt"]).unwrap();
        assert_eq!(o.skip_list, Some(PathBuf::from("skip.txt")));
        assert_eq!(exec(&[]).unwrap().skip_list, None);
    }

    #[test]
    fn feedback_threshold_reaches_exec_and_worker() {
        let default = ep9_vm::IsolateConfig::default().feedback_threshold;
        assert_eq!(parse_exec_args(&[]).unwrap().feedback_threshold, default);
        let o = parse_exec_args(&strings(&["--feedback-threshold", "0"])).unwrap();
        assert_eq!(o.feedback_threshold, 0);
        assert!(parse_exec_args(&strings(&["--feedback-threshold", "-1"])).is_err());
        let w = parse_worker_args(&strings(&["--feedback-threshold", "4294967295"])).unwrap();
        assert_eq!(w.feedback_threshold, u32::MAX);
        assert_eq!(parse_worker_args(&[]).unwrap().feedback_threshold, default);
    }

    /// `--feedback` (C-23): full or ics_only, for the parent and its workers; the default is
    /// the default of this build's preset (with the runner's default `jit` feature: `full`).
    #[test]
    fn feedback_reaches_exec_and_worker() {
        use ep9_vm::Feedback;
        let default = ep9_vm::ExecOptions::default().feedback_mode();
        #[cfg(feature = "jit")]
        assert_eq!(default, Feedback::FULL);
        assert_eq!(parse_exec_args(&[]).unwrap().feedback, default);
        assert_eq!(
            parse_worker_args(&[]).unwrap().exec.feedback_mode(),
            default
        );
        let o = parse_exec_args(&strings(&["--feedback", "ics_only"])).unwrap();
        assert_eq!(o.feedback, Feedback::ICS_ONLY);
        let w = parse_worker_args(&strings(&["--feedback", "full"])).unwrap();
        assert_eq!(w.exec.feedback_mode(), Feedback::FULL);
        assert!(parse_exec_args(&strings(&["--feedback", "jit"])).is_err());
        assert!(parse_worker_args(&strings(&["--feedback"])).is_err());
    }

    /// `--feedback window` needs the sampled tier (`--tier baseline` without `--force-tier`),
    /// for both the parent and its workers: without it, parse-negative tests would never create
    /// an isolate and could report success with an unsupported mode.
    #[test]
    fn feedback_window_needs_sampled_baseline() {
        use ep9_tier::TierFlags;
        use ep9_vm::{Feedback, Preset};
        for args in [
            &["--feedback", "window"][..],
            &["--preset", "jitless", "--feedback", "window"][..],
            &["--force-tier", "baseline", "--feedback", "window"][..],
            &[
                "--tier",
                "baseline",
                "--force-tier",
                "baseline",
                "--feedback",
                "window",
            ][..],
            &[
                "--force-tier",
                "baseline",
                "--tier",
                "baseline",
                "--feedback",
                "window",
            ][..],
            &[
                "--preset",
                "jitless",
                "--tier",
                "baseline",
                "--feedback",
                "window",
            ][..],
        ] {
            assert!(
                super::parse_exec_args(&strings(args)).is_err(),
                "exec: {args:?}"
            );
            assert!(
                super::parse_worker_args(&strings(args)).is_err(),
                "worker: {args:?}"
            );
        }
        super::t1_permit().expect("the T1 permit of the test process");
        let args = strings(&["--tier", "baseline", "--feedback", "window"]);
        let sampled = TierFlags {
            t1: true,
            force: false,
            ..TierFlags::OFF
        };
        match ep9_tier::exec_options(Preset::JIT, sampled) {
            Ok(want) => {
                let (o, t) = super::parse_exec_args(&args).unwrap();
                assert_eq!(
                    (o.preset, o.feedback, t),
                    (Preset::JIT, Feedback::WINDOW, sampled)
                );
                let (w, t) = super::parse_worker_args(&args).unwrap();
                assert_eq!((w.exec, t), (want, sampled));
            }
            Err(_) => {
                assert!(super::parse_exec_args(&args).is_err());
                assert!(super::parse_worker_args(&args).is_err());
            }
        }
    }

    /// `--lazy-eval` (A1 EVAL-LAZY): off, on or force, for the parent and its workers; the
    /// default of the engine with no flag. The usage text names that default.
    #[test]
    fn lazy_eval_reaches_exec_and_worker() {
        let default = LazyEval::DEFAULT;
        assert_eq!(parse_exec_args(&[]).unwrap().lazy_eval, default);
        assert_eq!(parse_worker_args(&[]).unwrap().lazy_eval, default);
        let line = format!("Function() bodies); default: {}\n", default.name());
        assert_eq!(usage_text().matches(&line).count(), 1, "{}", usage_text());
        for l in LazyEval::ALL {
            let args = strings(&["--lazy-eval", l.name()]);
            assert_eq!(parse_exec_args(&args).unwrap().lazy_eval, l);
            assert_eq!(parse_worker_args(&args).unwrap().lazy_eval, l);
            let args = strings(&["--lazy-files", l.name()]);
            assert_eq!(parse_exec_args(&args).unwrap().lazy_files, l);
            assert_eq!(parse_worker_args(&args).unwrap().lazy_files, l);
        }
        let args = strings(&["--lazy-files", "force", "--lazy-eval", "off"]);
        assert_eq!(parse_worker_args(&args).unwrap().lazy_files, LazyEval::Off);
        assert!(parse_exec_args(&strings(&["--lazy-files", "yes"])).is_err());
        assert!(parse_exec_args(&strings(&["--lazy-eval", "yes"])).is_err());
        assert!(parse_worker_args(&strings(&["--lazy-eval"])).is_err());
    }

    /// `--preset` (M5-P0-ORCH-10): jit or jitless, for the parent and its workers; a preset
    /// this build cannot run is a usage error, never a silent downgrade (M-R6); the feedback
    /// default follows the preset (jit: full, jitless: ics_only), and `--feedback` overrides
    /// it in either order.
    #[test]
    fn preset_reaches_exec_and_worker() {
        use ep9_vm::{ExecOptions, Feedback, Preset};
        let o = parse_exec_args(&[]).unwrap();
        assert_eq!(o.preset, ExecOptions::default().preset());
        let o = parse_exec_args(&strings(&["--preset", "jitless"])).unwrap();
        assert_eq!(
            (o.preset, o.feedback),
            (Preset::JITLESS, Feedback::ICS_ONLY)
        );
        let w = parse_worker_args(&strings(&["--preset", "jitless"])).unwrap();
        assert_eq!(w.exec, ExecOptions::jitless());
        for args in [
            ["--preset", "jitless", "--feedback", "full"],
            ["--feedback", "full", "--preset", "jitless"],
        ] {
            let o = parse_exec_args(&strings(&args)).unwrap();
            assert_eq!((o.preset, o.feedback), (Preset::JITLESS, Feedback::FULL));
            let w = parse_worker_args(&strings(&args)).unwrap().exec;
            assert_eq!(w, ExecOptions::jitless().feedback(Feedback::FULL));
        }
        match parse_exec_args(&strings(&["--preset", "jit"])) {
            Ok(o) => {
                assert!(Preset::JIT.available());
                assert_eq!((o.preset, o.feedback), (Preset::JIT, Feedback::FULL));
            }
            Err(e) => assert!(!Preset::JIT.available() && e.contains("jit feature"), "{e}"),
        }
        if !Preset::JIT.available() {
            assert!(parse_worker_args(&strings(&["--preset", "jit"])).is_err());
        }
        assert!(parse_exec_args(&strings(&["--preset", "hybrid"])).is_err());
        assert!(parse_worker_args(&strings(&["--preset"])).is_err());
    }

    #[test]
    fn strict_by_reaches_parse_and_its_worker() {
        let p = parse_parse_args(&strings(&["--strict-by", "opts"])).unwrap();
        assert_eq!(p.strict_by, parse::StrictBy::Opts);
        assert!(parse_parse_args(&strings(&["--strict-by", "x"])).is_err());
        let w =
            parse_parse_worker_args(&strings(&["--strict-by", "opts", "--test262", "/t"])).unwrap();
        assert_eq!(w.strict_by, parse::StrictBy::Opts);
        assert_eq!(w.test262, PathBuf::from("/t"));
        assert_eq!(
            parse_parse_worker_args(&[]).unwrap().strict_by,
            parse::StrictBy::Prefix
        );
        assert!(parse_parse_worker_args(&strings(&["--threads", "2"])).is_err());
    }
}
