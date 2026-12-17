#![forbid(unsafe_code)]
//! `ep9rt`: the dev binary of `ep9_rt` (lane L5, stages 1-5). The `ep9` binary does not link the
//! runtime before the join (stage 6, `ep9 run`).
//!
//! ```text
//!  main: args ─► panic hook ─► thread "ep9rt-isolate" (--stack-size MiB)
//!          Runtime::new ─► run_main ─► flush ─► std::process::exit(status)
//! ```
//!
//! The isolate thread ends the process with the run's status, so the isolate is not dropped
//! (its drop costs time at exit, and the process ends anyway). `EP9_RT_TRACE=startup` prints
//! the phases args, thread start (here), isolate, bootstrap, compile, run, loop (the runtime)
//! and exit (here) to stderr.

use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use ep9_frontend::LazyEval;
use ep9_rt::{Entry, EntryKind, Runtime, RuntimeOptions};

/// [`usage_text`] adds the lines of `--lazy-eval`.
const USAGE: &str = "\
usage: ep9rt [options] <file> [args...]
       ep9rt [options] -e <code> [args...]

options:
  -e, --eval <code>    run <code>, named [eval], as node does: a classic script with require,
                       module, exports, __filename and __dirname
  --module             run the source as an ES module
  --script             run the source as a classic script (the form of the ep9 CLI)
  --port <N>           serve the default export of an ES module <file> that has a fetch
                       function, on 127.0.0.1 at port <N> (0: a free port)
  --gc-stress[=<n>]    collect garbage before every n-th allocation (default 1) and run the
                       heap verifier after every collection
  --stack-size <MiB>   native stack of the isolate thread (default 64)
  -h, --help           print this text

A file runs in node's format: .mjs an ES module, .cjs CommonJS, .js by the type field of the
nearest package.json (module: an ES module, commonjs: CommonJS, none: node's syntax detection),
.json a JSON module. -e code with ES module syntax runs as a module.

exit status (node's codes): 0 = ok (or process.exitCode), n = process.exit(n), 1 = uncaught
error, unhandled rejection (or the process.exitCode that an exit listener sets) or compile
error, 7 = an uncaughtException listener threw, 13 = a top-level await that never settled;
2 = usage or I/O error, 70 = an ep9 bug.
globals (stage 3): setTimeout, clearTimeout, setInterval, clearInterval, setImmediate,
clearImmediate, queueMicrotask, process, console, Ep9.serve({ fetch, port, hostname }),
print(...args), gc(); require in CommonJS modules. Built-in modules: node:process, node:events, node:path, node:os, node:fs (sync),
node:module, node:timers, node:console.
";

const EXIT_USAGE: i32 = 2;
const EXIT_INTERNAL: u8 = 70;

/// The phase trace (`EP9_RT_TRACE=startup`), the form of the runtime's lines.
struct Trace(Option<Instant>);

impl Trace {
    fn new() -> Trace {
        let on = std::env::var_os("EP9_RT_TRACE").is_some_and(|v| v == "startup");
        Trace(on.then(Instant::now))
    }

    fn mark(&mut self, phase: &str) {
        if let Some(last) = self.0 {
            let now = Instant::now();
            eprintln!(
                "ep9rt-trace: {phase} {} ns",
                now.duration_since(last).as_nanos()
            );
            self.0 = Some(now);
        }
    }
}

/// The usage text: [`USAGE`] with the lines of `--lazy-eval` before that of `--help`. They name
/// the default from [`LazyEval::DEFAULT`], never by hand.
fn usage_text() -> String {
    let lazy = format!(
        "  --lazy-eval <mode>   eval code compiles its inner functions at their first call: off, on
                       (eval code of {} KiB or more whose top level makes no call) or force
                       (all eval code and Function() bodies); default: {}
",
        LazyEval::MIN_TEXT / 1024,
        LazyEval::DEFAULT.name()
    );
    USAGE.replacen("  -h, --help ", &format!("{lazy}  -h, --help "), 1)
}

fn lazy_eval(v: &str) -> Result<LazyEval, String> {
    LazyEval::ALL
        .into_iter()
        .find(|l| l.name() == v)
        .ok_or_else(|| format!("bad --lazy-eval value {v:?} (one of: off, on, force)"))
}

/// The value of `--port`: decimal digits, 0 to 65535.
fn port(v: &str) -> Result<u16, String> {
    v.parse::<u16>()
        .ok()
        .filter(|_| v.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| format!("bad --port value {v:?} (0..=65535)"))
}

/// The command line as runtime options; `None` for `--help`.
fn parse(argv: &[String]) -> Result<Option<RuntimeOptions>, String> {
    let mut opts = RuntimeOptions::default();
    let mut module = false;
    let mut script = false;
    let mut entry: Option<Entry> = None;
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        if entry.is_some() {
            // After the source, every argument is the program's (process.argv).
            opts.argv.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "-e" | "--eval" => {
                let code = it.next().ok_or("-e needs a value")?;
                entry = Some(Entry::Eval {
                    code: code.clone(),
                    kind: EntryKind::Auto,
                });
            }
            "--module" => module = true,
            "--script" => script = true,
            "--gc-stress" => opts.heap.gc_stress = 1,
            "--lazy-eval" => {
                opts.lazy_eval = lazy_eval(it.next().ok_or("--lazy-eval needs a value")?)?;
            }
            "--stack-size" => {
                let v = it.next().ok_or("--stack-size needs a value")?;
                opts.stack_mib = v
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=4096).contains(n))
                    .ok_or_else(|| format!("bad --stack-size value {v:?} (1..=4096)"))?;
            }
            a if a.starts_with("--lazy-eval=") => {
                opts.lazy_eval = lazy_eval(&a["--lazy-eval=".len()..])?;
            }
            "--port" => opts.port = Some(port(it.next().ok_or("--port needs a value")?)?),
            a if a.starts_with("--port=") => opts.port = Some(port(&a["--port=".len()..])?),
            a if a.starts_with("--gc-stress=") => {
                let v = &a["--gc-stress=".len()..];
                opts.heap.gc_stress = v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| format!("bad --gc-stress value {v:?}"))?;
            }
            a if a.starts_with('-') && a != "-" => return Err(format!("unknown flag {a:?}")),
            file => entry = Some(Entry::File(PathBuf::from(file))),
        }
    }
    opts.entry = match (entry.ok_or("no file and no -e")?, module, script) {
        (_, true, true) => return Err("--module and --script exclude each other".into()),
        (Entry::Eval { code, .. }, true, _) => Entry::Eval {
            code,
            kind: EntryKind::Module,
        },
        (Entry::Eval { code, .. }, _, true) => Entry::Eval {
            code,
            kind: EntryKind::Script,
        },
        (Entry::File(p), true, _) => Entry::Module(p),
        (Entry::File(p), _, true) => Entry::Script(p),
        (e, _, _) => e,
    };
    if opts.heap.gc_stress > 0 {
        opts.heap.verify_after_gc = true;
    }
    Ok(Some(opts))
}

/// The panic hook: a panic on any thread is an ep9 bug. One line, then exit 70 at once, so the
/// status is 70 whether the build unwinds or aborts (release: `panic = "abort"`). The form of
/// the ep9 CLI (`crates/ep9_cli/src/run.rs`).
fn internal_error(info: &std::panic::PanicHookInfo<'_>) {
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(ToString::to_string)
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into());
    // Write errors are ignored: a panic inside the hook would abort.
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "ep9rt: internal error: {msg} (this is an ep9 bug)");
    if let Some(at) = info.location() {
        let thread = std::thread::current();
        let _ = writeln!(
            err,
            "ep9rt: panicked at {at} on thread '{}'",
            thread.name().unwrap_or("?")
        );
    }
    let trace = std::backtrace::Backtrace::capture();
    if trace.status() == std::backtrace::BacktraceStatus::Captured {
        let _ = writeln!(err, "{trace}");
    }
    drop(err);
    // Flushes stdout (what the program printed so far), then ends every thread.
    std::process::exit(i32::from(EXIT_INTERNAL));
}

fn main() {
    let mut trace = Trace::new();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse(&argv) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{}", usage_text());
            return;
        }
        Err(m) => {
            eprintln!("ep9rt: {m}\n{}", usage_text());
            std::process::exit(EXIT_USAGE);
        }
    };
    trace.mark("args");
    std::panic::set_hook(Box::new(internal_error));
    let stack = opts.stack_mib << 20;
    let worker = std::thread::Builder::new()
        .name("ep9rt-isolate".into())
        .stack_size(stack)
        .spawn(move || {
            trace.mark("thread start");
            // Test hook (tests/cli.rs): a panic on the isolate thread.
            if std::env::var_os("EP9_RT_FAULT").is_some_and(|v| v == "panic") {
                panic!("injected panic (EP9_RT_FAULT=panic)");
            }
            let status = match Runtime::new(opts) {
                Ok(mut rt) => rt.run_main(),
                Err(e) => {
                    eprintln!("ep9rt: {e}");
                    e.exit_status()
                }
            };
            let _ = std::io::stdout().flush();
            trace.mark("exit");
            std::process::exit(i32::from(status))
        });
    match worker.map(std::thread::JoinHandle::join) {
        // The thread exits the process; a join returns only after a panic that skipped the hook.
        Ok(_) => {
            eprintln!("ep9rt: internal error: the isolate thread ended with no status");
            std::process::exit(i32::from(EXIT_INTERNAL));
        }
        Err(e) => {
            eprintln!("ep9rt: cannot start the isolate thread: {e}");
            std::process::exit(i32::from(EXIT_INTERNAL));
        }
    }
}
