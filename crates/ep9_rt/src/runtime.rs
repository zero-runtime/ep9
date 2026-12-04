//! [`Runtime`]: an isolate, its loop and its loader on one thread (lane L5 design section 4).
//!
//! ```text
//!  Runtime::new    Isolate::new_with(config, opts.exec)   (no mode name read: H40 rule 6)
//!                  print, gc; K and the timer globals      (bootstrap)
//!                  Shared in the thread-local              (rule A-1)
//!  run_main        run_entry (turn 0) ─► run_loop(Default) ─► a module entry still pending? ─► status
//! ```
//!
//! `EP9_RT_TRACE=startup` prints the ns of each phase to stderr (`ep9rt-trace: <phase> <ns> ns`):
//! isolate, bootstrap, compile, run, loop here; the binary adds args, thread start and exit.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use ep9_frontend::{CodegenError, CompileError, CompileOptions, Position, SourceOpts, Strictness};
use ep9_vm::{Isolate, IsolateConfig};

use crate::error::{EXIT_INTERNAL, EXIT_JS_ERROR, EXIT_OK, RtError};
use crate::hooks::COMPILER;
use crate::loop_::{
    Clock, LoopState, MonotonicClock, ParkReactor, RunMode, Stop, TestClock, Waker,
};
use crate::module::{EVAL_NAME, Format, Loader, cjs, plain, wrap_source};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions};
use crate::state::{self, Out, Shared};
use crate::turn::{EntryJob, VmHost};
use crate::{globals, keep};

/// The host script of a module entry: its completion value is a function that imports its
/// argument (`module::WRAP_NAME`, the entry wrapper; the loader resolves it from
/// `module::BOOT_NAME`).
const BOOT_SOURCE: &str = "(function (s) { return import(s); })";

/// The phase trace of `EP9_RT_TRACE=startup`.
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

/// An isolate with its event loop and module loader. Not `Send`: one per thread (rule A-1).
pub struct Runtime {
    isolate: Isolate,
    shared: Rc<Shared>,
    /// The entry until turn 0 takes it.
    entry: Option<Entry>,
    /// `RuntimeOptions::cwd`, if set, made absolute: the base of a relative entry path.
    cwd: Option<PathBuf>,
    /// The absolute directory of `[eval]` code: `cwd`, or the current directory of the process.
    base: PathBuf,
    /// The name of a module entry (the report of a top-level await that never settled).
    main: Option<String>,
    /// The exit status once a turn ended the run; then no turn runs.
    status: Option<u8>,
    trace: Trace,
}

impl Runtime {
    /// Makes the isolate with `opts.exec` (`Isolate::new_with`), its globals and the loop.
    /// [`RtError::ThreadTaken`] if this thread has a runtime.
    pub fn new(opts: RuntimeOptions) -> Result<Runtime, RtError> {
        if state::taken() {
            return Err(RtError::ThreadTaken);
        }
        let mut trace = Trace::new();
        let config = IsolateConfig {
            heap: opts.heap,
            dispatch: opts.dispatch,
            feedback_threshold: opts.feedback_threshold,
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&COMPILER),
            ..IsolateConfig::default()
        };
        let mut isolate =
            Isolate::new_with(config, opts.exec).map_err(|e| RtError::Isolate(e.to_string()))?;
        trace.mark("isolate");
        isolate.register_host_function("print", 1, globals::print);
        isolate.register_host_function("gc", 0, globals::gc);
        isolate
            .with_cx(|cx| {
                let k = keep::install(cx)?;
                cjs::install(cx, k)?;
                globals::install(cx, k)
            })
            .map_err(|e| RtError::Isolate(format!("the bootstrap failed: {}", e.message)))?;
        let clock: Box<dyn Clock> = match opts.clock {
            ClockKind::Monotonic => Box::new(MonotonicClock::new()),
            ClockKind::Test => Box::new(TestClock::new()),
        };
        // A relative cwd is made absolute once, here: the loader joins a script's name (an
        // entry path under the cwd) with its own base, so a relative cwd would apply again.
        let cwd = opts.cwd.map(|d| std::path::absolute(&d).unwrap_or(d));
        let base = match &cwd {
            Some(d) => d.clone(),
            None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        let shared = Rc::new(Shared {
            lp: crate::loop_::Loop::new(clock, Box::new(ParkReactor::new())),
            loader: Rc::new(RefCell::new(Loader::new(base.clone()))),
            out: Out::from(opts.stdio),
        });
        state::install(Rc::clone(&shared))?;
        trace.mark("bootstrap");
        Ok(Runtime {
            isolate,
            shared,
            entry: Some(opts.entry),
            cwd,
            base,
            main: None,
            status: None,
            trace,
        })
    }

    /// Runs the entry, the loop, and the end checks; flushes stdout; gives the exit status
    /// (H40 rule A-4: 0, 1 for an uncaught error or an unhandled rejection, 2 for I/O, 70 for an
    /// ep9 bug).
    pub fn run_main(&mut self) -> u8 {
        let status = match self.run_entry() {
            Ok(()) => self.run_rest(),
            Err(RtError::Js(s)) => s,
            Err(e) => {
                self.shared.out.error_line(&format!("ep9rt: {e}"));
                e.exit_status()
            }
        };
        self.shared.out.flush();
        status
    }

    fn run_rest(&mut self) -> u8 {
        self.run_loop(RunMode::Default);
        self.trace.mark("loop");
        if let Some(s) = self.status {
            return s;
        }
        let Some(name) = self.main.clone() else {
            return EXIT_OK;
        };
        // A module entry whose top-level await waits for nothing more (node: exit code 13 and
        // a warning, stage 3; the ep9 CLI: this Error).
        match self.isolate.with_cx(|cx| {
            let k = keep::of_global(cx)?;
            keep::main_pending(cx, k)
        }) {
            Ok(false) => EXIT_OK,
            Ok(true) => {
                let text =
                    format!("Uncaught Error: the top-level await of module {name} never settled");
                self.shared.out.error_line(&text);
                EXIT_JS_ERROR
            }
            Err(e) => {
                self.shared.out.error_line(&crate::turn::uncaught_text(&e));
                EXIT_JS_ERROR
            }
        }
    }

    /// Turn 0: reads and compiles the entry, runs it and the drain after it. Runs once; a
    /// second call does nothing. [`RtError::Js`] when the entry ended the run (its report is
    /// written).
    pub fn run_entry(&mut self) -> Result<(), RtError> {
        let Some(entry) = self.entry.take() else {
            return Ok(());
        };
        let job = self.entry_job(entry)?;
        self.trace.mark("compile");
        let r = VmHost::new(&mut self.isolate, Rc::clone(&self.shared)).run_entry(job);
        self.trace.mark("run");
        match r {
            crate::loop_::Turn::Continue => Ok(()),
            crate::loop_::Turn::Exit(s) => {
                self.status = Some(s);
                Err(RtError::Js(s))
            }
        }
    }

    /// The entry's file name as the runtime shows it: the path as given, or joined with
    /// `RuntimeOptions::cwd` (absolute).
    fn entry_path(&self, p: &Path) -> PathBuf {
        match &self.cwd {
            Some(d) => d.join(p),
            None => p.to_path_buf(),
        }
    }

    /// Reports a compile error of the entry `file` and ends the run (status 1, or 70 for an
    /// internal error). `cjs`: the source is in the CommonJS wrapper (line 1 columns move).
    fn entry_compile_error(&mut self, file: &str, e: &CodegenError, cjs: bool) -> RtError {
        self.shared
            .out
            .error_line(&compile_error_text(file, e, cjs));
        let status = if matches!(e, CodegenError::Internal(_)) {
            EXIT_INTERNAL
        } else {
            EXIT_JS_ERROR
        };
        self.status = Some(status);
        RtError::Js(status)
    }

    fn entry_job(&mut self, entry: Entry) -> Result<EntryJob, RtError> {
        let (file, source, goal, path) = match entry {
            Entry::Eval { code, kind } => {
                let goal = match kind {
                    EntryKind::Script => Goal::Script,
                    EntryKind::Module => Goal::Module,
                    EntryKind::Auto => Goal::Eval,
                };
                (EVAL_NAME.to_string(), code, goal, None)
            }
            Entry::File(p) => {
                let path = self.entry_path(&p);
                let (file, source) = read_entry(&path)?;
                let abs = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
                let format = self.shared.loader.borrow_mut().entry_format(&abs);
                let goal = match format {
                    Ok(Format::Esm) => Goal::Module,
                    Ok(f) => Goal::Cjs(f),
                    Err(e) => {
                        self.shared
                            .out
                            .error_line(&format!("Uncaught Error: {}", e.text()));
                        self.status = Some(EXIT_JS_ERROR);
                        return Err(RtError::Js(EXIT_JS_ERROR));
                    }
                };
                (file, source, goal, Some(path))
            }
            Entry::Module(p) => {
                let path = self.entry_path(&p);
                let (file, source) = read_entry(&path)?;
                (file, source, Goal::Module, Some(path))
            }
            Entry::Script(p) => {
                let path = self.entry_path(&p);
                let (file, source) = read_entry(&path)?;
                (file, source, Goal::Script, Some(path))
            }
        };
        // A module or a CommonJS module is named by its canonical path (so an import or a
        // require of the same file is the same module, as node's real path; on Windows with
        // no `\\?\` prefix, as the resolver's names); `-e` code by `[eval]`.
        let real = path
            .as_ref()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .map(plain);
        let name = real
            .as_ref()
            .map_or_else(|| file.clone(), |c| c.display().to_string());
        match goal {
            Goal::Script | Goal::Eval => {
                let opts = SourceOpts::script(Strictness::Sloppy);
                let unit = ep9_frontend::compile(&source, opts, CompileOptions::default())
                    .map_err(|e| self.entry_compile_error(&file, &e, false))?;
                if goal == Goal::Script {
                    return Ok(EntryJob::Script { unit, file });
                }
                let id = self.shared.loader.borrow_mut().eval_node();
                Ok(EntryJob::Eval {
                    unit,
                    id,
                    cwd: self.base.clone(),
                })
            }
            Goal::Cjs(format) => {
                let unit = if format == Format::Json {
                    None
                } else {
                    Some(
                        cjs::compile(&source)
                            .map_err(|e| self.entry_compile_error(&name, &e, true))?,
                    )
                };
                let full = real.unwrap_or_else(|| PathBuf::from(&name));
                let id = self
                    .shared
                    .loader
                    .borrow_mut()
                    .entry_node(&name, full, format);
                Ok(EntryJob::Cjs { id, unit })
            }
            Goal::Module => {
                let unit =
                    ep9_frontend::compile(&source, SourceOpts::module(), CompileOptions::default())
                        .map_err(|e| self.entry_compile_error(&file, &e, false))?;
                let boot =
                    ep9_frontend::compile_script_with_completion(BOOT_SOURCE, Strictness::Strict)
                        .map_err(|e| {
                        RtError::Isolate(format!("the boot script does not compile: {e:?}"))
                    })?;
                let wrap = ep9_frontend::compile(
                    &wrap_source(),
                    SourceOpts::module(),
                    CompileOptions::default(),
                )
                .map_err(|e| {
                    RtError::Isolate(format!("the entry wrapper does not compile: {e:?}"))
                })?;
                self.shared
                    .loader
                    .borrow_mut()
                    .set_entry(&name, real, unit, wrap);
                self.main = Some(name);
                Ok(EntryJob::Module { boot })
            }
        }
    }

    /// Runs the loop in `mode`. [`LoopState::Done`] when nothing keeps it alive or the run has
    /// ended.
    pub fn run_loop(&mut self, mode: RunMode) -> LoopState {
        if self.status.is_some() {
            return LoopState::Done;
        }
        let shared = Rc::clone(&self.shared);
        let mut host = VmHost::new(&mut self.isolate, Rc::clone(&shared));
        match shared.lp.run(&mut host, mode) {
            Stop::Done => LoopState::Done,
            Stop::Alive => LoopState::Alive,
            Stop::Exit(s) => {
                self.status = Some(s);
                LoopState::Done
            }
            // As a termination that JS sees in turn 0 (turn.rs): status 1. No report: no JS
            // was running.
            Stop::Terminated => {
                self.status = Some(EXIT_JS_ERROR);
                LoopState::Done
            }
        }
    }

    /// A handle that other threads use to wake the loop. To stop the runtime from another
    /// thread, call `terminate()` on [`Isolate::terminate_handle`](ep9_vm::Isolate::terminate_handle)
    /// (from [`Runtime::isolate`]) and then [`Waker::wake`]: the loop checks for a termination
    /// before each task and after the POLL wait, so a long timer sleep ends at once. The run
    /// ends with status 1.
    pub fn waker(&self) -> Waker {
        self.shared.lp.waker()
    }

    /// The isolate (for CLI flags such as `--gc-stats`; tests read the heap through it).
    pub fn isolate(&mut self) -> &mut Isolate {
        &mut self.isolate
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        state::uninstall();
    }
}

/// How turn 0 runs the entry source.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// A classic script (`--script`, `-e` with `EntryKind::Script`).
    Script,
    /// node's `-e` form (`EntryKind::Auto`): a classic script with the CommonJS names.
    Eval,
    /// An ES module.
    Module,
    /// A CommonJS module, or a JSON file of the CommonJS loader (rule R4).
    Cjs(Format),
}

/// Reads an entry file (UTF-8 only); the name is the path as given.
fn read_entry(path: &Path) -> Result<(String, String), RtError> {
    let bytes = std::fs::read(path)
        .map_err(|e| RtError::Io(format!("cannot read {}: {e}", path.display())))?;
    let source = String::from_utf8(bytes)
        .map_err(|_| RtError::Io(format!("{}: the file is not valid UTF-8", path.display())))?;
    Ok((path.display().to_string(), source))
}

/// `file:line:col: ` for a compile error position. `cjs`: the position is in the CommonJS
/// wrapper text (the columns of line 1 move back by the wrapper head).
fn at(file: &str, p: Option<Position>, cjs: bool) -> String {
    match p {
        Some(p) => {
            let column = if cjs {
                cjs::source_column(p.line, p.column)
            } else {
                p.column
            };
            format!("{file}:{}:{column}: ", p.line)
        }
        None => format!("{file}: "),
    }
}

/// The text of a compile error of the entry (the form of the ep9 CLI, `run.rs`).
fn compile_error_text(file: &str, e: &CodegenError, cjs: bool) -> String {
    let at = |p| at(file, p, cjs);
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            let first = errors.first();
            format!("{}SyntaxError: {}", at(first.position), first.message)
        }
        CodegenError::Compile(CompileError::Range(r)) => {
            format!("{}RangeError: {}", at(r.position), r.message)
        }
        CodegenError::Unsupported(u) => format!(
            "{}SyntaxError: ep9 BytecodeGen v0 does not support {} yet",
            at(Some(u.position)),
            u.feature
        ),
        CodegenError::Limit(m) => format!("{}RangeError: {m}", at(None)),
        CodegenError::Internal(m) => format!("{}internal BytecodeGen error: {m}", at(None)),
    }
}

/// Runs `opts` on a new thread with a `stack_mib` MiB stack ([`Runtime::new`], then
/// [`Runtime::run_main`]) and gives the exit status. A runtime that cannot start gives its
/// error's status (its text goes to the output of `opts.stdio`); a panic gives 70.
pub fn run(opts: RuntimeOptions) -> u8 {
    let stack = opts.stack_mib.saturating_mul(1 << 20);
    let out = Out::from(opts.stdio.clone());
    let worker = std::thread::Builder::new()
        .name("ep9rt-isolate".into())
        .stack_size(stack)
        .spawn(move || {
            let err = Out::from(opts.stdio.clone());
            match Runtime::new(opts) {
                Ok(mut rt) => rt.run_main(),
                Err(e) => {
                    err.error_line(&format!("ep9rt: {e}"));
                    e.exit_status()
                }
            }
        });
    match worker.map(std::thread::JoinHandle::join) {
        Ok(Ok(status)) => status,
        Ok(Err(_)) => {
            out.error_line("ep9rt: internal error: the runtime panicked (this is an ep9 bug)");
            EXIT_INTERNAL
        }
        Err(e) => {
            out.error_line(&format!("ep9rt: cannot start the isolate thread: {e}"));
            EXIT_INTERNAL
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule A-1: a second runtime on a thread is an error while the first lives.
    #[test]
    fn one_runtime_per_thread() {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let first = Runtime::new(RuntimeOptions::default()).expect("the first runtime");
                assert!(matches!(
                    Runtime::new(RuntimeOptions::default()),
                    Err(RtError::ThreadTaken)
                ));
                drop(first);
                let again = Runtime::new(RuntimeOptions::default());
                assert!(again.is_ok(), "a new runtime after the drop");
            })
            .expect("a thread")
            .join()
            .expect("no panic");
    }
}
