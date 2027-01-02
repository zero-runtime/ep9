//! The command line of the runtime: one front for 2 binaries, `ep9rt` (`src/bin/ep9rt.rs`) and
//! `ep9 run` (`crates/ep9_cli/src/runtime.rs`). What differs between them is in [`Front`].
//!
//! ```text
//!  main: args ─► panic hook ─► thread "ep9rt-isolate" (--stack-size MiB)
//!          Runtime::new ─► run_main ─► flush ─► after_run ─► std::process::exit(status)
//!        the main thread opens units ahead: those of the runtime, and with --unit-dir
//!        the folder and the entry's unit (`load::Ahead`)
//! ```
//!
//! The isolate thread ends the process with the run's status, so the isolate is not dropped
//! (its drop costs time at exit, and the process ends anyway). `EP9_RT_TRACE=startup` prints
//! the phases args, thread start (here), isolate, bootstrap, compile, run, loop (the runtime)
//! and exit (here) to stderr.
//!
//! A process that a program of the runtime started, and one with the name `node`, has node's command line:
//! `cli/node.rs`.

mod flags;
mod node;

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use ep9_frontend::LazyEval;
use ep9_vm::ExecOptions;

use crate::error::{EXIT_INTERNAL, EXIT_USAGE};
use crate::load::{OpenUnits, UnitFolder};
use crate::options::{Entry, EntryKind, RuntimeOptions};
use crate::runtime::{Trace, spawn};
pub(crate) use node::allowed_in_env;
pub use node::{CHILD_ENV, NodeOptions, is_node, is_only_node, parse_node};

/// The values that a binary gives to [`main`] (or [`parse_with`] and [`run_opts`]).
#[derive(Clone, Copy, Debug)]
pub struct Front {
    /// The name of the command in the usage text and in the messages of this module. The messages
    /// of the runtime itself (an uncaught error, a file that cannot be read) do not have it.
    pub program: &'static str,
    /// `RuntimeOptions::exec`.
    pub exec: ExecOptions,
    /// `RuntimeOptions::port` when the command line has no `--port`. A binary that gives one takes
    /// it from the env var `PORT` first: the usage text says so.
    pub default_port: Option<u16>,
    /// What opens the folder of `--unit-dir`. `None`: the binary has no unit loader, so the flag is
    /// unknown.
    pub units: Option<OpenUnits>,
    /// `RuntimeOptions::addons` when the command line has no `--no-addons`. False: the flag is unknown.
    pub addons: bool,
    /// Extra lines appended to the usage text of [`usage_text`] (binary-specific flags).
    pub extra_usage: &'static str,
    /// Hook called on the isolate thread right after `Runtime::run_main` and stdout flush, before
    /// the process exits (`std::process::exit`).
    pub after_run: Option<fn()>,
}

/// The usage text of `front`. The lines of `--lazy-eval` name the default from
/// [`LazyEval::DEFAULT`], never by hand.
pub fn usage_text(front: &Front) -> String {
    let program = front.program;
    let extra = front.extra_usage;
    let (lazy_kib, lazy_default) = (LazyEval::MIN_TEXT / 1024, LazyEval::DEFAULT.name());
    let (file_kib, files_default) = (ep9_frontend::MIN_FILE / 1024, LazyEval::FILES.name());
    let default = match front.default_port {
        Some(port) => format!(
            "; default {port}; the
                       env var PORT sets the default"
        ),
        None => String::new(),
    };
    let unit_dir = match front.units {
        Some(_) => {
            "  --unit-dir <dir>     the bytecode units of rolldown-plugin-ep9 (the folder of units.json): an
                       ES module file with a unit of its text runs with no compile; a unit that
                       does not fit gives a warning, and the file is compiled. A unit is code, as
                       a native addon is: give only units that you built
"
        }
        None => "",
    };
    let addons = match front.addons {
        true => {
            "  --no-addons          load no native addon (a .node file)
  --force-node-api-uncaught-exceptions-policy
                       an exception in a callback of an old addon is an uncaught exception, not a warning
"
        }
        false => "",
    };
    format!(
        "\
usage: {program} [options] <file> [args...]
       {program} [options] -e <code> [args...]

options:
  -e, --eval <code>    run <code>, named [eval], as node does: a classic script with require,
                       module, exports, __filename and __dirname
  -p, --print <code>   the same, and print its value
  -                    run the text of stdin
  -c, --check          compile the file, do not run it
  -r, --require <id>, --import <id>  load a module before the program
  --module             run the source as an ES module
  --script             run the source as a classic script (the form of the ep9 CLI)
  --port <N>           serve the default export of an ES module <file> that has a fetch
                       function, on 127.0.0.1 at port <N> (0: a free port{default})
  --gc-stress[=<n>]    collect garbage before every n-th allocation (default 1) and run the
                       heap verifier after every collection
  --stack-size <MiB>   native stack of the isolate thread (default 64; RegExp needs 2 or more)
{unit_dir}  --facts-out <file>   when the program ends, write to <file> what it did, for `ep9c build --facts`:
                       each file of the main thread that was compiled from its text. A program that
                       a signal ends writes nothing
  --load-stats         print the counts of the compiles and the units to stderr, after the first
                       turn and at the end
  --inspect[=<port>]   listen for a debugger (Chrome DevTools Protocol) on this port of 127.0.0.1
                       (default 9229; 0: a free one). A client can read files and run code as
                       this program, so no other address is possible
  --inspect-brk[=<port>]  the same, and wait for a client before the first statement
  --inspect-port=<port>   the port for the 2 flags above
  --lazy-eval <mode>   eval code compiles its inner functions at their first call: off, on
                       (eval code of {lazy_kib} KiB or more) or force (all eval code and
                       Function() bodies); default: {lazy_default}
  --lazy-files <mode>  the same for the files of the program (no TypeScript): off, on (a file of
                       {file_kib} KiB or more) or force (all); off with --lazy-eval off;
                       default: {files_default}
  --test               run test files (node:test): those that the patterns <file> [args...] name, or
                       those with the names of tests; each one in a process of its own. Also
                       --test-only, --test-name-pattern, --test-skip-pattern, --test-reporter,
                       --test-reporter-destination, --test-concurrency, --test-timeout,
                       --test-isolation=<process|none>, --test-shard, --test-force-exit,
                       --test-update-snapshots, --test-global-setup, --test-rerun-failures,
                       --test-randomize, --test-random-seed, --experimental-test-tag-filter and
                       --experimental-test-module-mocks, as in node
  --enable-source-maps the lines of a stack show the source that a sourceMappingURL comment names
{addons}  --expose-gc          nothing: the function gc() is always there
  --title=<text>, --no-warnings, --conditions=<name>, ...  the options of node that this runtime
                       has a use for; those that it has none for are taken and do nothing. The
                       env var NODE_OPTIONS can have them too. A process that the program
                       starts has node's command line (process.execPath file.js, -e, -p)
  -h, --help           print this text

A file runs in node's format: .mjs an ES module, .cjs CommonJS, .js by the type field of the
nearest package.json (module: an ES module, commonjs: CommonJS, none: node's syntax detection),
.json a JSON module. -e code with ES module syntax runs as a module. TypeScript runs with no
build step and no type check: .mts, .cts and .ts as .mjs, .cjs and .js (no .tsx, no decorators);
class fields follow useDefineForClassFields and target of the file's tsconfig.json.

exit status (node's codes): 0 = ok (or process.exitCode), n = process.exit(n), 1 = uncaught
error, unhandled rejection (or the process.exitCode that an exit listener sets) or compile
error, 7 = an uncaughtException listener threw, 13 = a top-level await that never settled;
2 = usage or I/O error, 70 = an ep9 bug.
globals (stage 3): setTimeout, clearTimeout, setInterval, clearInterval, setImmediate,
clearImmediate, queueMicrotask, process, console, Ep9.serve({{ fetch, port, hostname }}),
print(...args), gc(); require in CommonJS modules. Built-in modules: node:assert, node:buffer,
node:child_process, node:cluster, node:console, node:crypto, node:dgram, node:events, node:fs,
node:fs/promises, node:https, node:module, node:os, node:path, node:perf_hooks, node:process, node:readline,
node:readline/promises, node:stream, node:test, node:timers, node:tls, node:tty, node:url, node:util, node:v8,
node:vm, node:worker_threads.
{extra}"
    )
}

fn facts_out(v: &str) -> Result<PathBuf, String> {
    if v.is_empty() {
        return Err("--facts-out needs a file name".into());
    }
    Ok(v.into())
}

fn lazy_eval(v: &str) -> Result<LazyEval, String> {
    lazy_switch("--lazy-eval", v)
}

/// The value of the switch `flag`.
fn lazy_switch(flag: &str, v: &str) -> Result<LazyEval, String> {
    LazyEval::ALL
        .into_iter()
        .find(|l| l.name() == v)
        .ok_or_else(|| format!("bad {flag} value {v:?} (one of: off, on, force)"))
}

/// The value of `--port`: decimal digits, 0 to 65535.
fn port(v: &str) -> Result<u16, String> {
    v.parse::<u16>()
        .ok()
        .filter(|_| v.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| format!("bad --port value {v:?} (0..=65535)"))
}

/// The value of `--unit-dir`.
fn unit_folder(front: &Front, v: &str) -> Result<Option<UnitFolder>, String> {
    if v.is_empty() {
        return Err("--unit-dir needs a folder name".into());
    }
    Ok(front.units.map(|open| UnitFolder {
        dir: PathBuf::from(v),
        open,
    }))
}

/// Matches a `--` flag where Node normalizes `_` to `-` in the flag name (before any `=`).
fn is_node_flag(arg: &str, canonical: &str) -> bool {
    if arg.len() != canonical.len() || !arg.starts_with("--") {
        return false;
    }
    let (a_name, a_val) = arg.split_once('=').unwrap_or((arg, ""));
    let (c_name, c_val) = canonical.split_once('=').unwrap_or((canonical, ""));
    a_val == c_val
        && a_name.len() == c_name.len()
        && a_name
            .bytes()
            .zip(c_name.bytes())
            .all(|(a, c)| a == c || (a == b'_' && c == b'-'))
}

/// What `--enable-source-maps` and its opposite say, on the command line and in the `execArgv` of a worker.
pub(crate) fn source_maps_flag(arg: &str) -> Option<bool> {
    [
        ("--enable-source-maps", true),
        ("--no-enable-source-maps", false),
    ]
    .into_iter()
    .find_map(|(flag, on)| is_node_flag(arg, flag).then_some(on))
}

/// The command line as runtime options; `None` for `--help`. `extra_flag` receives any
/// unrecognized flag before the entry (`<file>` or `-e <code>`) together with the remaining
/// arguments iterator: `None` treats the flag as unknown, `Some(Ok(()))` accepts it, and
/// `Some(Err(msg))` fails parsing with `msg`.
///
/// The options of node that are not the front's go to [`NodeOptions`].
pub fn parse_with(
    front: &Front,
    argv: &[String],
    extra_flag: impl FnMut(&str, &mut std::slice::Iter<'_, String>) -> Option<Result<(), String>>,
) -> Result<Option<RuntimeOptions>, String> {
    parse_from(front, argv, NodeOptions::default(), extra_flag)
}

/// [`parse_with`] behind the options that the environment gives (`NODE_OPTIONS` and its like).
pub fn parse_run(
    front: &Front,
    argv: &[String],
    extra_flag: impl FnMut(&str, &mut std::slice::Iter<'_, String>) -> Option<Result<(), String>>,
) -> Result<Option<RuntimeOptions>, String> {
    let mut node = NodeOptions::default();
    node.take_env(argv).map_err(|errors| errors.join("\n"))?;
    parse_from(front, argv, node, extra_flag)
}

/// Whether `process.execArgv` shows this option of the front: node has it too.
fn is_shown(arg: &str) -> bool {
    arg.starts_with("--inspect")
        || source_maps_flag(arg).is_some()
        || ["--no-addons", "--expose-gc"]
            .iter()
            .any(|f| is_node_flag(arg, f))
        || arg.contains("force-node-api-uncaught-exceptions-policy")
}

fn parse_from(
    front: &Front,
    argv: &[String],
    mut node: NodeOptions,
    mut extra_flag: impl FnMut(&str, &mut std::slice::Iter<'_, String>) -> Option<Result<(), String>>,
) -> Result<Option<RuntimeOptions>, String> {
    let mut opts = RuntimeOptions {
        exec: front.exec,
        addons: front.addons,
        ..RuntimeOptions::default()
    };
    let mut module = false;
    let mut script = false;
    let mut entry: Option<Entry> = None;
    let mut end_of_options = false;
    let mut inspect = crate::inspect::Flags::default();
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        if entry.is_some() || node.has_eval() {
            // After the source, every argument is the program's (process.argv).
            opts.argv.push(arg.clone());
            continue;
        }
        if end_of_options {
            if node.on("--test") {
                opts.argv.push(arg.clone());
                entry = Some(Entry::Tests);
            } else if arg == "-" {
                entry = Some(Entry::Stdin);
            } else {
                entry = Some(Entry::File(PathBuf::from(arg)));
            }
            continue;
        }
        if arg == "--" {
            end_of_options = true;
            continue;
        }
        if is_shown(arg) {
            node.exec_argv.push(arg.clone());
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "-e" | "--eval" => {
                let code = it.next().ok_or("-e needs a value")?;
                node.eval(arg, code);
            }
            "--module" => module = true,
            "--script" => script = true,
            "--gc-stress" => opts.heap.gc_stress = 1,
            "--lazy-files" => {
                let v = it.next().ok_or("--lazy-files needs a value")?;
                opts.lazy_files = lazy_switch("--lazy-files", v)?;
            }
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
            a if a.starts_with("--lazy-files=") => {
                opts.lazy_files = lazy_switch("--lazy-files", &a["--lazy-files=".len()..])?;
            }
            a if a.starts_with("--lazy-eval=") => {
                opts.lazy_eval = lazy_eval(&a["--lazy-eval=".len()..])?;
            }
            "--load-stats" => opts.load_stats = true,
            "--facts-out" => {
                opts.facts_out = Some(facts_out(it.next().ok_or("--facts-out needs a value")?)?);
            }
            a if a.starts_with("--facts-out=") => {
                opts.facts_out = Some(facts_out(&a["--facts-out=".len()..])?);
            }
            "--debug-stress" => opts.debug_stress = true,
            a if front.addons && is_node_flag(a, "--no-addons") => {
                node.set_switch("--addons", false);
                opts.addons = false;
            }
            a if front.addons
                && (is_node_flag(a, "--force-node-api-uncaught-exceptions-policy")
                    || is_node_flag(a, "--force-node-api-uncaught-exceptions-policy=true")) =>
            {
                node.set_switch("--force-node-api-uncaught-exceptions-policy", true);
                opts.addon_errors = true;
            }
            a if front.addons
                && is_node_flag(a, "--no-force-node-api-uncaught-exceptions-policy") =>
            {
                node.set_switch("--force-node-api-uncaught-exceptions-policy", false);
                opts.addon_errors = false;
            }
            "--expose-gc" | "--expose_gc" => {}
            a if source_maps_flag(a).is_some() => {
                let on = source_maps_flag(a) == Some(true);
                node.set_switch("--enable-source-maps", on);
                opts.source_maps = on;
            }
            "--unit-dir" if front.units.is_some() => {
                let v = it.next().ok_or("--unit-dir needs a value")?;
                opts.units = unit_folder(front, v)?;
            }
            a if a.starts_with("--unit-dir=") && front.units.is_some() => {
                opts.units = unit_folder(front, &a["--unit-dir=".len()..])?;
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
            a if a.starts_with("--inspect") => match inspect.take(a) {
                Some(taken) => taken?,
                None => return Err(format!("unknown flag {a:?}")),
            },
            a if a.starts_with('-') && a != "-" => {
                let left = it.as_slice();
                match extra_flag(a, &mut it) {
                    Some(res) => {
                        res?;
                    }
                    None => {
                        let at = argv.len() - left.len() - 1;
                        let taken = node.take(argv.get(at..).unwrap_or_default())?;
                        let Some(more) = taken.and_then(|n| n.checked_sub(1)) else {
                            return Err(format!("unknown flag {a:?}"));
                        };
                        it = left.get(more..).unwrap_or_default().iter();
                    }
                }
            }
            pattern if node.on("--test") => {
                opts.argv.push(pattern.to_owned());
                entry = Some(Entry::Tests);
            }
            "-" => entry = Some(Entry::Stdin),
            file => entry = Some(Entry::File(PathBuf::from(file))),
        }
    }
    if let Some(text) = node.check().into_iter().next() {
        return Err(text);
    }
    if entry.is_none() && (node.has_eval() || node.on("--check") || node.on("--test")) {
        entry = node.entry(&mut opts.argv);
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
    if opts.facts_out.is_some() && opts.units.is_some() {
        return Err("--facts-out does not go with --unit-dir".into());
    }
    opts.inspect = inspect.options();
    // The runtime uses the port for a file entry only.
    opts.port = opts.port.or(front.default_port);
    if opts.heap.gc_stress > 0 {
        opts.heap.verify_after_gc = true;
    }
    node.apply(front, &mut opts);
    Ok(Some(opts))
}

/// The panic hook: a panic on any thread is an ep9 bug. One line, then exit 70 at once, so the
/// status is 70 whether the build unwinds or aborts (release: `panic = "abort"`). The form of
/// the ep9 CLI (`crates/ep9_cli/src/run.rs`).
fn internal_error(program: &str, info: &std::panic::PanicHookInfo<'_>) {
    let msg = info
        .payload()
        .downcast_ref::<&str>()
        .map(ToString::to_string)
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into());
    // Write errors are ignored: a panic inside the hook would abort.
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{program}: internal error: {msg} (this is an ep9 bug)");
    if let Some(at) = info.location() {
        let thread = std::thread::current();
        let _ = writeln!(
            err,
            "{program}: panicked at {at} on thread '{}'",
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

/// Runs `opts` on a fresh isolate thread (`"ep9rt-isolate"`). It returns only when the isolate
/// thread could not start or ended without exiting the process (status 70). A program that ran
/// flushes stdout, calls `front.after_run` (if set), and ends the process with its own status.
pub fn run_opts(front: &Front, opts: RuntimeOptions) -> ExitCode {
    run_opts_traced(front, opts, Trace::new())
}

fn run_opts_traced(front: &Front, opts: RuntimeOptions, mut trace: Trace) -> ExitCode {
    let program = front.program;
    let after_run = front.after_run;
    // (`process.chdir` does not move it.)
    let facts_out = opts
        .facts_out
        .as_ref()
        .map(|p| std::path::absolute(p).unwrap_or(p.clone()));
    trace.mark("args");
    std::panic::set_hook(Box::new(move |info| internal_error(program, info)));
    // There is no host here whose handlers of signals must come back.
    ep9_platform::signal::own_process();
    let worker = spawn(opts, move |start| {
        trace.mark("thread start");
        // Test hook (tests/cli.rs): a panic on the isolate thread.
        if std::env::var_os("EP9_RT_FAULT").is_some_and(|v| v == "panic") {
            panic!("injected panic (EP9_RT_FAULT=panic)");
        }
        let status = match start.runtime() {
            Ok(mut rt) => {
                let mut status = rt.run_main();
                if let Some(Err(e)) = facts_out.map(|path| rt.write_facts(&path)) {
                    eprintln!("{program}: {e}");
                    // (The error of the program comes first.)
                    status = if status == 0 { EXIT_USAGE } else { status };
                }
                // The process ends now, so its memory goes back as a whole: no walk over the heap, the
                // units and the tables. A debug build drops them: the checks of the drop run. The
                // sockets close in both: Windows resets a connection that the end of a process
                // closes, and its client loses the bytes that it did not read yet.
                if !cfg!(debug_assertions) {
                    rt.close_sockets();
                    core::mem::forget(rt);
                }
                status
            }
            Err(e) => {
                eprintln!("{program}: {e}");
                e.exit_status()
            }
        };
        let _ = std::io::stdout().flush();
        trace.mark("exit");
        if let Some(after) = after_run {
            after();
        }
        std::process::exit(i32::from(status))
    });
    match worker.map(std::thread::JoinHandle::join) {
        // The thread exits the process; a join returns only after a panic that skipped the hook.
        Ok(_) => {
            eprintln!("{program}: internal error: the isolate thread ended with no status");
        }
        Err(e) => {
            eprintln!("{program}: cannot start the isolate thread: {e}");
        }
    }
    ExitCode::from(EXIT_INTERNAL)
}

/// The command line of a process: `argv` are its arguments, `program` is the name that its parent gave it.
/// With [`is_node`] it is node's; else that of [`main`].
pub fn main_as(front: &Front, program: Option<&std::ffi::OsStr>, argv: &[String]) -> ExitCode {
    if !is_node(program) {
        return main(front, argv);
    }
    let trace = Trace::new();
    let program = program.map_or_else(|| "node".into(), |p| p.to_string_lossy());
    match parse_node(front, &program, argv, |_, _| None) {
        Ok(opts) => run_opts_traced(front, opts, trace),
        Err(code) => code,
    }
}

/// Runs the command line `argv` (the arguments after the name of the command). It returns only when
/// no program ran: after `--help` (status 0), a usage error (2) or an isolate thread that could not
/// start (70). A program that ran ends the process with its own status.
pub fn main(front: &Front, argv: &[String]) -> ExitCode {
    let trace = Trace::new();
    let program = front.program;
    let opts = match parse_run(front, argv, |_, _| None) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{}", usage_text(front));
            return ExitCode::SUCCESS;
        }
        Err(m) => {
            eprintln!("{program}: {m}\n{}", usage_text(front));
            return ExitCode::from(EXIT_USAGE);
        }
    };
    run_opts_traced(front, opts, trace)
}

#[cfg(test)]
pub(crate) mod tests {
    use ep9_vm::Feedback;

    use super::*;

    pub(crate) fn front(program: &'static str, default_port: Option<u16>) -> Front {
        Front {
            program,
            exec: ExecOptions::default(),
            default_port,
            units: None,
            addons: false,
            extra_usage: "",
            after_run: None,
        }
    }

    fn parse(front: &Front, argv: &[String]) -> Result<Option<RuntimeOptions>, String> {
        parse_with(front, argv, |_, _| None)
    }

    fn port_of(default_port: Option<u16>, args: &[&str]) -> Option<u16> {
        let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
        let opts = parse(&front("ep9rt", default_port), &argv).expect("no usage error");
        opts.expect("no --help").port
    }

    #[test]
    fn a_port_of_the_command_line_wins_over_the_default() {
        assert_eq!(port_of(None, &["a.mjs"]), None);
        assert_eq!(port_of(None, &["--port", "0", "a.mjs"]), Some(0));
        assert_eq!(port_of(Some(3000), &["a.mjs"]), Some(3000));
        assert_eq!(port_of(Some(3000), &["--port", "0", "a.mjs"]), Some(0));
        assert_eq!(port_of(Some(0), &["--port=8080", "a.mjs"]), Some(8080));
        // After the file, the arguments are the program's.
        assert_eq!(port_of(Some(3000), &["a.mjs", "--port", "0"]), Some(3000));
    }

    #[test]
    fn test_files_get_the_flags_in_front_of_the_patterns() {
        let of = |program, args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            parse(&front(program, None), &argv).map(|o| o.expect("no --help"))
        };
        let o = of("ep9 run", &["--test", "--no-warnings", "a/*.js", "--x"]).expect("good");
        assert_eq!(o.entry, Entry::Tests);
        assert_eq!(o.argv, ["a/*.js", "--x"]);
        assert_eq!(o.tests.flags, ["--no-warnings"]);
        let o = of("ep9rt", &["--test", "--test-only"]).expect("good");
        assert_eq!((o.entry, o.argv.len()), (Entry::Tests, 0));
        assert_eq!(o.tests.flags, ["--test-only"]);
        // With no --test the flags are for the tests of the file.
        let o = of("ep9rt", &["--test-only", "a.js"]).expect("good");
        assert_eq!(o.entry, Entry::File("a.js".into()));
        assert!(o.tests.only && !o.tests.test);
        assert!(of("ep9rt", &["--test", "-e", "1"]).is_err());
    }

    #[test]
    fn the_usage_text_names_the_command_and_its_default_port() {
        let text = usage_text(&front("ep9rt", None));
        assert!(text.starts_with("usage: ep9rt [options] <file> [args...]\n       ep9rt "));
        assert!(text.contains("(0: a free port)\n"), "{text}");
        assert!(text.contains("Ep9.serve({ fetch, port, hostname }),"));
        let text = usage_text(&front("ep9 run", Some(3000)));
        assert!(text.starts_with("usage: ep9 run [options] <file> [args...]\n       ep9 run "));
        let port = "port <N> (0: a free port; default 3000; the\n                       \
                    env var PORT sets the default)\n  --gc-stress";
        assert!(text.contains(port), "{text}");
    }

    #[test]
    fn the_flag_of_the_source_maps_has_the_forms_of_node() {
        let on = |args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            let opts = parse(&front("ep9rt", None), &argv).expect("no usage error");
            opts.expect("no --help").source_maps
        };
        assert!(!on(&["a.js"]));
        assert!(on(&["--enable-source-maps", "a.js"]));
        assert!(on(&["--enable_source_maps", "a.js"]));
        assert!(!on(&[
            "--enable-source-maps",
            "--no-enable-source-maps",
            "a.js"
        ]));
        assert!(!on(&["a.js", "--enable-source-maps"]));
    }

    /// `--lazy-eval` of both binaries (A1 EVAL-LAZY): no flag = the default of the engine, and a
    /// flag after the file is the program's.
    #[test]
    fn the_lazy_eval_switch() {
        let mode = |args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            let opts = parse(&front("ep9 run", Some(3000)), &argv)?;
            Ok::<_, String>(opts.expect("no --help").lazy_eval)
        };
        assert_eq!(mode(&["a.mjs"]), Ok(LazyEval::DEFAULT));
        assert_eq!(mode(&["a.mjs", "--lazy-eval=force"]), Ok(LazyEval::DEFAULT));
        for l in LazyEval::ALL {
            assert_eq!(mode(&["--lazy-eval", l.name(), "a.mjs"]), Ok(l));
            let flag = format!("--lazy-eval={}", l.name());
            assert_eq!(mode(&[&flag, "a.mjs"]), Ok(l));
        }
        assert!(mode(&["--lazy-eval"]).is_err());
        assert!(mode(&["--lazy-eval=yes", "a.mjs"]).is_err());
    }

    #[test]
    fn the_unit_folder_needs_a_front_with_an_opener() {
        let parse = |front: &Front, args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            parse(front, &argv).map(|o| o.expect("no --help"))
        };
        let with = Front {
            units: Some(|_| Err("a test".into())),
            ..front("ep9 run", Some(3000))
        };
        for args in [
            &["--unit-dir", "u", "a.mjs"][..],
            &["--unit-dir=u", "a.mjs"],
        ] {
            let o = parse(&with, args).expect("no usage error");
            assert_eq!(o.units.expect("a folder").dir, PathBuf::from("u"));
            assert!(!o.load_stats);
            let without = parse(&front("ep9rt", None), args);
            assert!(
                without
                    .unwrap_err()
                    .starts_with("unknown flag \"--unit-dir")
            );
        }
        let bad = parse(&with, &["--unit-dir"]).unwrap_err();
        assert_eq!(bad, "--unit-dir needs a value");
        assert!(parse(&with, &["--unit-dir=", "a.mjs"]).is_err());
        let o = parse(&front("ep9rt", None), &["--load-stats", "a.mjs"]);
        assert!(o.is_ok_and(|o| o.load_stats && o.units.is_none()));
        assert!(usage_text(&with).contains("  --unit-dir <dir> "));
        assert!(!usage_text(&front("ep9rt", None)).contains("--unit-dir"));
        assert!(usage_text(&front("ep9rt", None)).contains("\n  --load-stats  "));
    }

    /// `--facts-out`: the files are whole, and a unit has no text to take the facts of.
    #[test]
    fn the_file_for_the_facts() {
        let with = Front {
            units: Some(|_| Err("a test".into())),
            ..front("ep9 run", Some(3000))
        };
        let parse = |args: &[&str]| {
            let argv: Vec<String> = args.iter().map(ToString::to_string).collect();
            parse(&with, &argv).map(|o| o.expect("no --help"))
        };
        for args in [
            &["--facts-out", "f", "a.mjs"][..],
            &["--facts-out=f", "a.mjs"],
        ] {
            let o = parse(args).expect("no usage error");
            assert_eq!(o.facts_out.as_deref(), Some("f".as_ref()));
            assert_eq!(o.files_mode(), LazyEval::Off);
        }
        assert!(parse(&["a.mjs", "--facts-out=f"]).is_ok_and(|o| o.facts_out.is_none()));
        for bad in [&["--facts-out"][..], &["--facts-out=", "a.mjs"]] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        let both = parse(&["--unit-dir", "u", "--facts-out", "f", "a.mjs"]);
        assert_eq!(both.unwrap_err(), "--facts-out does not go with --unit-dir");
    }

    #[test]
    fn parse_with_extra_flag_stops_after_entry_and_skips_flag_values() {
        let with_units = Front {
            units: Some(|_| Err("a test".into())),
            ..front("ep9 run", Some(3000))
        };
        let to_vec = |a: &[&str]| a.iter().map(ToString::to_string).collect::<Vec<String>>();

        // Recognizes extra flags before the entry and stops calling extra_flag after the entry.
        let mut seen: Vec<String> = Vec::new();
        let argv = to_vec(&["--x", "val", "--y=1", "a.mjs", "--x", "ignored", "--y=2"]);
        let opts = parse_with(&with_units, &argv, |arg, it| match arg {
            "--x" => {
                let v = it.next().expect("value");
                seen.push(format!("{arg}={v}"));
                Some(Ok(()))
            }
            a if a.starts_with("--y=") => {
                seen.push(a.to_string());
                Some(Ok(()))
            }
            _ => None,
        })
        .expect("no usage error")
        .expect("no --help");
        assert_eq!(seen, ["--x=val", "--y=1"]);
        assert_eq!(opts.argv, ["--x", "ignored", "--y=2"]);

        // Also stops after -e <code>.
        let mut seen: Vec<String> = Vec::new();
        let argv = to_vec(&["-e", "1", "--x"]);
        let opts = parse_with(&with_units, &argv, |arg, _| {
            seen.push(arg.to_string());
            Some(Ok(()))
        })
        .expect("no usage error")
        .expect("no --help");
        assert!(seen.is_empty(), "{seen:?}");
        assert_eq!(opts.argv, ["--x"]);

        // Values of built-in flags are never passed to extra_flag.
        for args in [
            &["--unit-dir", "--extra", "a.mjs"][..],
            &["--port", "--extra", "a.mjs"],
            &["-e", "--extra"],
            &["--stack-size", "--extra", "a.mjs"],
            &["--lazy-eval", "--extra", "a.mjs"],
        ] {
            let mut called: Vec<String> = Vec::new();
            let _ = parse_with(&with_units, &to_vec(args), |arg, _| {
                called.push(arg.to_string());
                Some(Ok(()))
            });
            assert!(called.is_empty(), "{args:?}: {called:?}");
        }

        // Propagates errors from extra_flag and rejects flags where extra_flag returns None.
        let err = parse_with(&with_units, &to_vec(&["--bad", "a.mjs"]), |arg, _| {
            (arg == "--bad").then(|| Err("bad extra".to_string()))
        })
        .unwrap_err();
        assert_eq!(err, "bad extra");

        let err = parse_with(&with_units, &to_vec(&["--nope", "a.mjs"]), |_, _| None).unwrap_err();
        assert_eq!(err, "unknown flag \"--nope\"");
    }

    #[test]
    fn usage_text_appends_extra_usage() {
        let base = usage_text(&front("ep9 run", Some(3000)));
        let extra = "\nextra flags:\n  --custom  example\n";
        let with_extra = Front {
            extra_usage: extra,
            ..front("ep9 run", Some(3000))
        };
        assert_eq!(usage_text(&with_extra), format!("{base}{extra}"));
    }

    /// The options of the front reach the runtime as they are (the seat of the T1 options).
    #[test]
    fn the_exec_options_are_those_of_the_front() {
        let default = ExecOptions::default();
        let other = if default.feedback_mode() == Feedback::FULL {
            Feedback::ICS_ONLY
        } else {
            Feedback::FULL
        };
        let front = Front {
            exec: default.feedback(other),
            ..front("ep9 run", Some(3000))
        };
        assert_ne!(front.exec, default);
        let opts = parse(&front, &["a.mjs".to_string()]).expect("no usage error");
        assert_eq!(opts.expect("no --help").exec, front.exec);
    }

    #[test]
    fn double_dash_and_extra_flags_in_parse_from() {
        let f = front("ep9 run", None);
        let to_vec = |a: &[&str]| a.iter().map(ToString::to_string).collect::<Vec<String>>();

        let o = parse(&f, &to_vec(&["--", "app.js", "--foo"]))
            .expect("ok")
            .expect("opts");
        assert_eq!(o.entry, Entry::File("app.js".into()));
        assert_eq!(o.argv, ["--foo"]);
        assert!(o.node.exec_argv.is_empty());

        let o = parse(&f, &to_vec(&["--no-warnings", "--", "-dash.js", "arg"]))
            .expect("ok")
            .expect("opts");
        assert_eq!(o.entry, Entry::File("-dash.js".into()));
        assert_eq!(o.argv, ["arg"]);
        assert_eq!(o.node.exec_argv, ["--no-warnings"]);

        let o = parse(&f, &to_vec(&["--test", "--", "a.test.js", "--x"]))
            .expect("ok")
            .expect("opts");
        assert_eq!(o.entry, Entry::Tests);
        assert_eq!(o.argv, ["a.test.js", "--x"]);

        // Ep9-only extra flags must not leak into process.execArgv.
        let o = parse_with(
            &f,
            &to_vec(&["--tier=baseline", "--no-warnings", "a.js"]),
            |a, _| a.starts_with("--tier=").then_some(Ok(())),
        )
        .expect("ok")
        .expect("opts");
        assert_eq!(o.node.exec_argv, ["--no-warnings"]);

        // Explicit CLI --no-enable-source-maps must override NODE_OPTIONS --enable-source-maps.
        let mut node = NodeOptions::default();
        node.set_switch("--enable-source-maps", true);
        let o = parse_from(
            &f,
            &to_vec(&["--no-enable-source-maps", "a.js"]),
            node,
            |_, _| None,
        )
        .expect("ok")
        .expect("opts");
        assert!(!o.source_maps);
    }
}
