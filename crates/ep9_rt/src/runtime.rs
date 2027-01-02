//! [`Runtime`]: an isolate, its loop and its loader on one thread (lane L5 design section 4).
//!
//! ```text
//!  Runtime::new    Isolate::new_with(config, opts.exec)   (no mode name read: H40 rule 6)
//!                  print, gc; K, the timer globals, the lazy process and console (bootstrap)
//!                  Shared in the thread-local              (rule A-1)
//!  run_main        run_entry (turn 0)
//!                  ─► loop { run_loop(Default); 'beforeExit' turn; alive again? }
//!                  ─► a module entry still pending? node's warning, exit code 13
//!                  ─► the 'exit' turn ─► status (stage 3: node's exit codes)
//! ```
//!
//! The status (node's rules, stage 3): `process.exit(n)` gives n (RT call C1: the code is
//! stored before the termination); an uncaught error or an unhandled rejection 1; a listener of
//! `uncaughtException` that throws 7; a top-level await that never settles 13; else
//! `process.exitCode`, else 0. A status is the low 8 bits of the code.
//!
//! `EP9_RT_TRACE=startup` prints the ns of each phase to stderr (`ep9rt-trace: <phase> <ns> ns`):
//! isolate, bootstrap, compile, run, loop here; `cli.rs` adds args, thread start and exit.

pub(crate) mod line;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, FileKind, Position, SourceOpts, Strictness,
};
use ep9_vm::{ErrorKind, Isolate, IsolateConfig};

use crate::error::{EXIT_INTERNAL, EXIT_JS_ERROR, EXIT_OK, RtError};
use crate::hooks::{COMPILER, lazy_hooks};
use crate::load::{
    self, Ahead, Asked, Compile, EntryFile, FileCode, Form, NotCommonJs, UnitFolder,
};
use crate::loop_::{
    Clock, LoopState, MonotonicClock, ParkReactor, RunMode, Stop, TestClock, Waker,
};
use crate::module::typescript::{self, Found};
use crate::module::{EVAL_NAME, Format, Loader, cjs, compile_file, detect, file_url, wrap_source};
use crate::node::{buffer, perf_hooks, process, worker, worker_threads};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions};
use crate::state::{self, ExitState, Out, ProcInfo, Shared};
use crate::turn::{EntryJob, VmHost};
use crate::{globals, keep};

/// node's exit code for a top-level await of the entry that never settled.
const EXIT_UNSETTLED_TLA: i32 = 13;

/// The name of `-e` code that runs as an ES module (node's name).
pub(crate) const EVAL_MODULE_NAME: &str = "[eval1]";

/// The host script of a module entry: its completion value is a function that imports its
/// argument (`module::WRAP_NAME`, the entry wrapper; the loader resolves it from
/// `module::BOOT_NAME`).
pub(crate) const BOOT_SOURCE: &str = include_str!("module/lib/boot.ts");

/// The phase trace of `EP9_RT_TRACE=startup` (`cli.rs` has its own one, for its phases).
pub(crate) struct Trace(Option<Instant>);

impl Trace {
    pub(crate) fn new() -> Trace {
        let on = std::env::var_os("EP9_RT_TRACE").is_some_and(|v| v == "startup");
        Trace(on.then(Instant::now))
    }

    pub(crate) fn mark(&mut self, phase: &str) {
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
    /// `RuntimeOptions::units` until turn 0 opens the folder.
    units: Option<UnitFolder>,
    /// What another thread opens for turn 0 ([`Start::runtime`]).
    ahead: Option<Receiver<Ahead>>,
    /// `RuntimeOptions::cwd`, if set, made absolute: the base of a relative entry path.
    cwd: Option<PathBuf>,
    /// The absolute directory of `[eval]` code: `cwd`, or the current directory of the process.
    base: PathBuf,
    /// The name of a module entry (the report of a top-level await that never settled).
    main: Option<String>,
    /// The entry wrapper calls `K.serveMain` (the default-export rule: `RuntimeOptions::port`).
    serve_main: bool,
    /// The exit status once a turn ended the run; then no turn runs.
    status: Option<u8>,
    /// The run came to its end by itself: no `process.exit()`, no uncaught error.
    at_end: bool,
    /// Addon teardown (`end_addons` or `Drop`) already ran for this runtime.
    addons_ended: bool,
    trace: Trace,
}

/// [`set_snapshot`].
static SNAPSHOT: std::sync::OnceLock<ep9_vm::Snapshot> = std::sync::OnceLock::new();

/// Gives each later runtime of the process, workers too, the startup snapshot `image`
/// (`Isolate::from_snapshot`), for the builtin table `ep9_builtins::TABLE`. The first call counts.
pub fn set_snapshot(image: ep9_vm::Snapshot) {
    let _ = SNAPSHOT.set(image);
}

impl Runtime {
    /// Makes the isolate with `opts.exec` (`Isolate::new_with`), its globals and the loop.
    /// [`RtError::ThreadTaken`] if this thread has a runtime.
    pub fn new(opts: RuntimeOptions) -> Result<Runtime, RtError> {
        Runtime::make(opts, None)
    }

    /// The runtime of a worker, on its thread (`node/worker.rs`).
    pub(crate) fn new_worker(opts: RuntimeOptions, me: worker::Me) -> Result<Runtime, RtError> {
        Runtime::make(opts, Some(me))
    }

    fn make(mut opts: RuntimeOptions, me: Option<worker::Me>) -> Result<Runtime, RtError> {
        if state::taken() {
            return Err(RtError::ThreadTaken);
        }
        // Clamp once to the compiled capability so resolver, workers, hooks, and permit agree.
        opts.addons = crate::node::addon::enabled(opts.addons);
        load::reset();
        #[cfg(debug_assertions)]
        ep9_vm::internals::set_entry_check(Some(state::nothing_held));
        let workers = worker::State::new(&opts, me);
        let node_start = Instant::now();
        let mut trace = Trace::new();
        ep9_frontend::set_lazy_files(opts.files_mode());
        let config = IsolateConfig {
            heap: opts.heap,
            dispatch: opts.dispatch,
            feedback_threshold: opts.feedback_threshold,
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&COMPILER),
            ..IsolateConfig::default()
        };
        let mut isolate = Isolate::from_snapshot(config, opts.exec, SNAPSHOT.get().copied())
            .map_err(|e| RtError::Isolate(e.to_string()))?;
        isolate.set_lazy_eval_hooks(lazy_hooks(opts.lazy_eval));
        if opts.debug_stress {
            isolate.debug_stress();
        }
        isolate.set_site_text_hook(Some(ep9_frontend::site_text));
        trace.mark("isolate");
        let v8_start = Instant::now();
        isolate.register_host_function("print", 1, globals::print);
        isolate.register_host_function("gc", 0, globals::gc);
        // The default-export rule is for module files (R40 MD-8); `-e` code has no port.
        let port = match &opts.entry {
            Entry::Eval { .. } | Entry::Stdin | Entry::Tests => None,
            Entry::File(_) | Entry::Module(_) | Entry::Script(_) => opts.port,
        };
        // HH-2: `import.meta` gets node's keys (`module::meta`).
        isolate.set_import_meta_hook(Some(crate::module::meta::fill));
        isolate.set_module_error_hook(Some(crate::module::error::hook));
        // HH-13: the hooks of `module.registerHooks` run before an `import()`.
        isolate.set_import_hook(Some(crate::module::custom::import_hook));
        // HH-14: the loader looks into `require.cache` before it takes what it knows of a file.
        isolate.set_module_load_hook(Some(crate::module::load_hook));
        // `codeGeneration.strings: false` of a node:vm context.
        isolate.set_compile_strings_hook(Some(crate::node::vm::compile_strings));
        isolate
            .with_cx(|cx| {
                let k = keep::install(cx)?;
                cjs::install(cx, k)?;
                globals::install(cx, k)?;
                match port {
                    Some(port) => crate::serve::install_main(cx, k, port),
                    None => Ok(()),
                }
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
        let exec_path = std::env::current_exe()
            // (macOS gives the name of a link; Linux and libuv give the file behind it)
            .map(|p| match cfg!(target_os = "macos") {
                true => std::fs::canonicalize(&p).unwrap_or(p),
                false => p,
            })
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let mut argv = vec![exec_path.clone()];
        let is_eval = matches!(opts.entry, Entry::Eval { .. }) && !workers.is_worker();
        let entry_path = match &opts.entry {
            Entry::File(p) | Entry::Module(p) | Entry::Script(p) => Some(match &cwd {
                Some(d) => d.join(p),
                None => p.clone(),
            }),
            // (node: a worker shows the name of its text; none for a data: URL)
            Entry::Eval { kind, .. } if workers.is_worker() && *kind == EntryKind::Auto => {
                argv.push(worker::EVAL_NAME.to_string());
                None
            }
            Entry::Eval { .. } | Entry::Stdin | Entry::Tests => None,
        };
        if let Some(p) = entry_path {
            // (a worker: the path that its parent gave, with no search for the file)
            let p = workers.file().map_or(p, Path::to_path_buf);
            argv.push(line::resolved(&p).display().to_string());
        }
        argv.extend(opts.argv.iter().cloned());
        let files = crate::node::Files::new(workers.files());
        let stdio = crate::node::stdio::State::new(workers.outs());
        let shared = Rc::new(Shared {
            lp: crate::loop_::Loop::new(clock, Box::new(ParkReactor::new())),
            loader: Rc::new(RefCell::new(Loader::with_conditions(
                base.clone(),
                opts.addons,
                opts.node.list("--conditions"),
            ))),
            out: Out::from(opts.stdio),
            proc: ProcInfo {
                argv,
                is_eval,
                exec_path,
                cwd: workers.cwd(&base),
                title: RefCell::new(opts.node.text("--title").map(str::to_owned)),
                start: workers.start(),
            },
            node: std::sync::Arc::clone(&opts.node),
            preloading: Default::default(),
            stdin_text: Default::default(),
            exit: ExitState::default(),
            terminate: isolate.terminate_handle(),
            ticks_maybe: Cell::new(false),
            tick_threw: Cell::new(false),
            threads: worker_threads::State::new(workers.names()),
            workers,
            gc_log: Default::default(),
            perf: Default::default(),
            globs: Default::default(),
            module_class: Cell::new(false),
            module_hooks: Cell::new(false),
            late_main: RefCell::default(),
            uncaught_place: std::cell::RefCell::default(),
            uncaught_shown: std::cell::RefCell::default(),
            uncaught_lines: std::cell::RefCell::default(),
            source_maps: crate::node::source_map::cache::SourceMaps::new(opts.source_maps),
            vm: RefCell::default(),
            vm_contexts: Default::default(),
            console: Default::default(),
            patterns: RefCell::default(),
            serve: crate::serve::State::default(),
            timers: crate::node::timers::State::default(),
            hooks: Default::default(),
            channels: Default::default(),
            tests: crate::node::test_runner::State::new(opts.tests),
            files,
            dirs: crate::node::Dirs::default(),
            stdio,
            children: crate::node::Children::default(),
            signals: Default::default(),
            watches: Default::default(),
            #[cfg(target_os = "linux")]
            trees: Default::default(),
            dns: Default::default(),
            http: Default::default(),
            crypto: Default::default(),
            tls: Default::default(),
            block_lists: Default::default(),
            zlib: Default::default(),
            units: load::Units::new(opts.load_stats),
            addons: crate::node::addon::State::new(opts.addons, opts.addon_errors),
            inspect: Default::default(),
        });
        let marks = &shared.perf.marks;
        marks.set_at(perf_hooks::Mark::NodeStart, node_start);
        marks.set_at(perf_hooks::Mark::V8Start, v8_start);
        marks.set(perf_hooks::Mark::Environment);
        state::install(Rc::clone(&shared))?;
        if let Some(title) = opts.node.text("--title")
            && !shared.workers.is_worker()
        {
            ep9_os::set_title(title);
        }
        isolate
            .with_cx(|cx| {
                crate::node::line::start(cx, &opts.node)?;
                match shared.workers.is_worker() {
                    true => Ok(()),
                    false => crate::node::line::channel_to_parent(cx),
                }
            })
            .map_err(|e| RtError::Isolate(format!("the options failed: {}", e.message)))?;
        if let Some(o) = &opts.inspect {
            crate::inspect::start(o, &mut isolate, &shared);
        }
        trace.mark("bootstrap");
        shared.perf.marks.set(perf_hooks::Mark::BootstrapComplete);
        Ok(Runtime {
            isolate,
            shared,
            entry: Some(opts.entry),
            units: opts.units,
            ahead: None,
            cwd,
            base,
            main: None,
            serve_main: port.is_some(),
            status: None,
            at_end: false,
            addons_ended: false,
            trace,
        })
    }

    /// `--facts-out`: what the units of this thread did, after [`Runtime::run_main`].
    pub(crate) fn write_facts(&self, path: &Path) -> Result<(), String> {
        let facts = ep9_vm::abi::export_all_facts(&self.isolate)?;
        std::fs::write(path, facts).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Runs the entry, the loop, and the end checks; flushes stdout; gives the exit status
    /// (H40 rule A-4: 0, 1 for an uncaught error or an unhandled rejection, 2 for I/O, 70 for an
    /// ep9 bug).
    pub fn run_main(&mut self) -> u8 {
        let entry = self.run_entry();
        // `--load-stats`: a server ends by a signal, so the block is here too, not only at the end.
        self.note_native();
        self.shared.units.print_stats(&self.shared.out);
        let status = match entry {
            Ok(()) => self.run_rest(),
            Err(RtError::Js(s)) => s,
            // (a worker with no entry file: node's error comes from its CommonJS loader)
            Err(e) if self.shared.workers.is_worker() => {
                match self.shared.proc.argv.get(1) {
                    Some(file) if matches!(e, RtError::Io(_)) && !Path::new(file).is_file() => {
                        worker::no_file(&mut self.isolate, file);
                    }
                    _ => {
                        let text = e.to_string();
                        worker::no_entry(&mut self.isolate, ErrorKind::Error, &text, None);
                    }
                }
                EXIT_JS_ERROR
            }
            Err(e) => {
                self.shared.out.error_line(&format!("ep9rt: {e}"));
                e.exit_status()
            }
        };
        self.note_native();
        self.shared.units.print_stats(&self.shared.out);
        let exited = self.shared.exit.stop.get().is_some() && !self.shared.workers.is_worker();
        if exited || self.shared.workers.ends_itself() {
            // Jobs still run in a worker behind the error that ends it, and behind its 'exit' event: what they
            // wrote can wait in a stream, and their calls of `node:fs` for a turn. And a `process.exit()` at the
            // end of the stack had no room for this.
            VmHost::new(&mut self.isolate, Rc::clone(&self.shared)).hand_over();
        }
        // No thread of the program lives longer than its main thread, also one with `unref()`. What the
        // workers wrote waits in the list of the program by then.
        let all = worker::stop_all(&self.shared) || self.shared.workers.is_worker();
        self.end_addons();
        // (the output of the program goes out before the end of the debugger)
        if all {
            crate::node::stdio::finish(&self.shared);
        } else {
            crate::node::stdio::finish_beside(&self.shared);
        }
        // The end of the code cache, which is one for the process: not at the end of a worker. It comes behind the
        // workers, which can still fill it, and behind the output: nobody who reads that waits for the cache.
        if !self.shared.workers.is_worker() {
            load::finish_code_cache();
            self.shared.units.print_stats(&self.shared.out);
        }
        if let Some(inspector) = self.shared.inspect.get() {
            inspector.end(&self.shared);
        }
        if !all {
            // A worker hangs in a call of the system: a common exit could wait for it, or run handlers
            // beside it.
            self.remove_socket_files();
            ep9_os::exit_now(i32::from(status));
        }
        status
    }

    /// The cleanup hooks and the finalizers of the addons. In the main thread not after `process.exit()` or an
    /// uncaught error (`status.is_some() && !at_end`), as in node: they end the process at once, behind the async work.
    /// Shared by `run_main` and `Drop` so stepped embedders follow the same rule.
    fn end_addons(&mut self) {
        if self.addons_ended {
            return;
        }
        self.addons_ended = true;
        if self.closes_handles() {
            crate::node::addon::end(&mut self.isolate, &self.shared.addons);
        } else {
            crate::node::addon::finish_works();
        }
    }

    /// node closes its handles at the end of a worker and at the own end of the main program, not after
    /// `process.exit()` or an uncaught error there.
    fn closes_handles(&self) -> bool {
        self.shared.workers.is_worker() || self.at_end || self.status.is_none()
    }

    /// Takes the counts of the native unit code of the isolate for `--load-stats`.
    fn note_native(&mut self) {
        let counts = self.isolate.with_cx(|cx| Ok(cx.unit_code_counts()));
        load::note_native(&counts.unwrap_or_default());
    }

    /// After turn 0: the loop and the `beforeExit` event until nothing keeps the loop alive,
    /// then the top-level await check, then the `exit` event; gives the status.
    fn run_rest(&mut self) -> u8 {
        loop {
            self.run_loop(RunMode::Default);
            if let Some(s) = self.status {
                return s;
            }
            if self.shared.hooks.counts.waits() {
                // node: `EmitProcessBeforeExit` calls the `destroy` hooks first
                let shared = Rc::clone(&self.shared);
                let t = VmHost::new(&mut self.isolate, Rc::clone(&self.shared))
                    .turn(|cx, _| crate::node::async_hooks::run_destroyed(cx, &shared));
                if let crate::loop_::Turn::Exit(s) = t {
                    self.status = Some(s);
                    return s;
                }
            }
            let code = self.shared.exit.exit_code.get().unwrap_or(0);
            let t = VmHost::new(&mut self.isolate, Rc::clone(&self.shared))
                .turn(|cx, k| process::before_exit(cx, k, code));
            if let crate::loop_::Turn::Exit(s) = t {
                self.status = Some(s);
                return s;
            }
            if !self.shared.lp.alive() {
                break;
            }
        }
        self.trace.mark("loop");
        self.shared.perf.marks.set(perf_hooks::Mark::LoopExit);
        if let Some(name) = self.main.clone() {
            // A module entry whose top-level await waits for nothing more: node's warning and
            // exit code 13 (unless process.exitCode is set).
            match self.isolate.with_cx(|cx| {
                let k = keep::of_global(cx)?;
                keep::main_pending(cx, k)
            }) {
                Ok(false) => {}
                Ok(true) => {
                    // node names the module by its URL (`file:///C:/..` on Windows).
                    let at = file_url(&name, cfg!(windows)).unwrap_or(name);
                    self.shared.out.error_line(&format!(
                        "Warning: Detected unsettled top-level await at {at}"
                    ));
                    if self.shared.exit.exit_code.get().is_none() {
                        self.shared.exit.exit_code.set(Some(EXIT_UNSETTLED_TLA));
                    }
                }
                Err(e) => {
                    self.shared.out.error_line(&crate::turn::uncaught_text(&e));
                    self.status = Some(EXIT_JS_ERROR);
                    return EXIT_JS_ERROR;
                }
            }
        }
        let code = self.shared.exit.exit_code.get().unwrap_or(0);
        let t = VmHost::new(&mut self.isolate, Rc::clone(&self.shared))
            .last_turn(|cx, k| process::exit_event(cx, k, code));
        let status = match t {
            // (node: an error of an 'exit' listener does not change the code of a worker)
            crate::loop_::Turn::Exit(_) if self.shared.workers.is_worker() => EXIT_OK,
            crate::loop_::Turn::Exit(s) => s,
            crate::loop_::Turn::Continue => {
                self.at_end = true;
                ExitState::status(self.shared.exit.exit_code.get().unwrap_or(EXIT_OK.into()))
            }
        };
        self.status = Some(status);
        status
    }

    /// Turn 0: reads and compiles the entry, runs it and the drain after it. Runs once; a
    /// second call does nothing. [`RtError::Js`] when the entry ended the run (its report is
    /// written).
    pub fn run_entry(&mut self) -> Result<(), RtError> {
        let Some(entry) = self.entry.take() else {
            return Ok(());
        };
        let mut read = None;
        if let Some(UnitFolder { dir, open }) = self.units.take() {
            let dir = self.entry_path(&dir);
            // No answer: the other thread is gone, so this one does its work.
            let ahead = self.ahead.take().and_then(|a| a.recv().ok());
            read = self.shared.units.open(open, &dir, ahead, &self.shared.out);
        }
        self.preload(&entry)?;
        if let Entry::File(path) = &entry
            && self.ran_by_program(path)?
        {
            return Ok(());
        }
        let job = self.entry_job(entry, read)?;
        self.trace.mark("compile");
        if self.shared.node.on("--check") && !self.shared.workers.is_worker() {
            // (`-c`: it compiles, and that is all)
            self.status = Some(EXIT_OK);
            return Err(RtError::Js(EXIT_OK));
        }
        let mut host = VmHost::new(&mut self.isolate, Rc::clone(&self.shared));
        let r = match crate::inspect::before_entry(&mut host, &job) {
            crate::loop_::Turn::Continue => host.run_entry(job),
            end => end,
        };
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
    fn entry_compile_error(
        &mut self,
        file: &str,
        source: &str,
        e: &CodegenError,
        cjs: bool,
    ) -> RtError {
        if self.shared.workers.is_worker() {
            let file = match file {
                EVAL_NAME => worker::EVAL_NAME,
                file => file,
            };
            let (at, kind, message) = compile_error_parts(file, e, cjs);
            worker::no_entry(
                &mut self.isolate,
                kind,
                &message,
                Some(at.trim_end_matches(": ")),
            );
        } else if self.shared.node.argv0.is_some() && !matches!(e, CodegenError::Internal(_)) {
            let text = line::syntax_text(file, source, e, cjs);
            self.shared.out.error_line(&text);
        } else {
            self.shared
                .out
                .error_line(&compile_error_text(file, e, cjs));
        }
        let status = if matches!(e, CodegenError::Internal(_)) {
            EXIT_INTERNAL
        } else {
            EXIT_JS_ERROR
        };
        self.status = Some(status);
        RtError::Js(status)
    }

    /// The job of `entry`; `read`: the entry file, if the other thread read it.
    fn entry_job(
        &mut self,
        entry: Entry,
        mut read: Option<EntryFile>,
    ) -> Result<EntryJob, RtError> {
        let mut read_entry = |path: &Path| {
            let text = match &mut read {
                Some(e) => std::mem::replace(&mut e.text, Ok(String::new())),
                None => read_entry(path),
            };
            text.map(|text| (path.display().to_string(), text))
        };
        let print = self.shared.node.on("--print") && !self.shared.workers.is_worker();
        let mut text_name = EVAL_NAME;
        let entry = match self.found_entry(entry)? {
            line::Found0::File(entry) => entry,
            line::Found0::Text(code, kind, name) => {
                text_name = name;
                Entry::Eval { code, kind }
            }
        };
        let (file, source, goal, path) = match entry {
            Entry::Tests => return Ok(EntryJob::Tests),
            Entry::Eval { code, kind } => {
                let goal = match kind {
                    EntryKind::Script => Goal::Script,
                    EntryKind::Module => Goal::Module,
                    EntryKind::Auto => Goal::Eval,
                    EntryKind::CommonJs => Goal::EvalCommonJs,
                };
                (text_name.to_string(), code, goal, None)
            }
            // (`found_entry` read it)
            Entry::Stdin => (text_name.to_string(), String::new(), Goal::Eval, None),
            Entry::File(p) => {
                let path = self.entry_path(&p);
                let abs = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
                let format = self.shared.loader.borrow_mut().entry_format(&abs);
                // Decide from the resolved format so symlinks (.node <-> .cjs) follow their target;
                // on a resolution error for non-.node paths, let read_entry report I/O errors as before.
                let (file, source) = match &format {
                    Ok(Format::Addon) => (path.display().to_string(), String::new()),
                    Err(_) if path.extension() == Some(std::ffi::OsStr::new("node")) => {
                        (path.display().to_string(), String::new())
                    }
                    _ => read_entry(&path)?,
                };
                let goal = match format {
                    Ok(Format::Esm) => Goal::Module,
                    // node's syntax detection (rule R4, stage 3): decided at the compile below.
                    Ok(Format::Detect) => Goal::Detect,
                    Ok(f) => Goal::Cjs(f),
                    Err(e) if self.shared.workers.is_worker() => {
                        worker::no_entry(&mut self.isolate, ErrorKind::Error, &e.text(), None);
                        self.status = Some(EXIT_JS_ERROR);
                        return Err(RtError::Js(EXIT_JS_ERROR));
                    }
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
        let (real, ahead) = match read {
            Some(e) => (e.real, Some(e.asked)),
            None => {
                let real = path.as_ref().and_then(|p| load::real_path(p).ok());
                (real, None)
            }
        };
        let name = real
            .as_ref()
            .map_or_else(|| file.clone(), |c| c.display().to_string());
        // The name for the code cache: none for the text of stdin (`/dev/stdin`), whose real path can be
        // that of a file.
        let device = path.as_ref().is_some_and(|p| load::is_device(p));
        let cache_name = if device { String::new() } else { name.clone() };
        // The bytecode unit of an ES module file (`load.rs`); `-e` code has no path.
        let mut asked: Option<Asked> = None;
        if let Some(p) = &real {
            match goal {
                Goal::Module | Goal::Detect => {
                    asked = ahead.unwrap_or_else(|| load::ask(p, &source));
                }
                Goal::Cjs(_) | Goal::Script => load::refuse(p),
                Goal::Eval | Goal::EvalCommonJs => {}
            }
        }
        // How a compile of the source counts (`load.rs`).
        let what = if path.is_some() {
            Compile::File
        } else {
            Compile::Text
        };
        // The unit of a module that the code cache knew before the format was clear.
        let mut known: Option<Box<ep9_bytecode::VerifiedUnit>> = None;
        // TypeScript (`module/typescript.rs`): a CommonJS entry ends here, a module goes on. A unit with an
        // import or export entry says that the file is a module.
        let proved = goal == Goal::Detect && asked.as_ref().is_some_and(Asked::proves_module);
        let goal =
            if matches!(goal, Goal::Detect | Goal::Cjs(_)) && typescript::is(&name) && !proved {
                let flags = self.shared.loader.borrow_mut().typescript.for_entry(&name);
                match typescript::commonjs_entry(&cache_name, &source, flags, goal == Goal::Detect)
                {
                    Ok(Found::CommonJs(unit)) => {
                        if let Some(a) = asked {
                            a.refuse();
                        }
                        return Ok(self.cjs_entry(&name, real, Format::Cjs, Some(*unit)));
                    }
                    Ok(Found::Module(unit)) => {
                        known = unit;
                        Goal::Module
                    }
                    Err(e) => {
                        if let Some(a) = asked {
                            a.take();
                        }
                        return Err(self.entry_compile_error(&name, &source, &e, true));
                    }
                }
            } else {
                goal
            };
        // node's syntax detection: a `.js` entry with no type, or `-e` code, that does not
        // compile as CommonJS (a script) and compiles as a module is an ES module. A unit that fits
        // and has an import or export entry needs no check.
        let goal = match goal {
            Goal::Detect if asked.as_ref().is_some_and(Asked::proves_module) => Goal::Module,
            Goal::Detect => match cjs::compile_or_module(&cache_name, &source, None) {
                Ok(unit) => {
                    if let Some(a) = asked {
                        a.refuse();
                    }
                    return Ok(self.cjs_entry(&name, real, Format::Cjs, Some(unit)));
                }
                Err(NotCommonJs::Module(unit)) => {
                    known = Some(unit);
                    Goal::Module
                }
                Err(NotCommonJs::Error(e))
                    if is_syntax(&e)
                        && (detect::module_ok(&source, what) || detect::is_module_syntax(&e)) =>
                {
                    Goal::Module
                }
                Err(NotCommonJs::Error(e)) => {
                    // No code runs, but the unit of the file was asked for: its line, its warning.
                    if let Some(a) = asked {
                        a.take();
                    }
                    return Err(self.entry_compile_error(&name, &source, &e, true));
                }
            },
            Goal::Eval | Goal::EvalCommonJs => {
                load::count(what);
                let compiled = if print {
                    ep9_frontend::compile_script_with_completion(&source, Strictness::Sloppy)
                } else {
                    let opts = SourceOpts::script(Strictness::Sloppy);
                    ep9_frontend::compile(&source, opts, CompileOptions::default())
                };
                let compiled = compiled.or_else(|e| self.eval_types(&source, goal, e, &mut known));
                match compiled {
                    Ok(unit) => {
                        let id = self.shared.loader.borrow_mut().eval_node();
                        return Ok(EntryJob::Eval {
                            unit,
                            id,
                            cwd: self.base.clone(),
                            name: text_name,
                            code: source,
                            print,
                        });
                    }
                    Err(e)
                        if goal == Goal::Eval
                            && is_syntax(&e)
                            && (detect::esm_syntax(&source, what)
                                || detect::is_module_syntax(&e)) =>
                    {
                        Goal::Module
                    }
                    Err(_) if known.is_some() => Goal::Module,
                    Err(e) => return Err(self.entry_compile_error(&file, &source, &e, false)),
                }
            }
            g => g,
        };
        if print && path.is_none() && goal == Goal::Module {
            let text = "[ERR_EVAL_ESM_CANNOT_PRINT]: --print cannot be used with ESM input";
            self.shared.out.error_line(&format!("Error {text}"));
            self.status = Some(EXIT_JS_ERROR);
            return Err(RtError::Js(EXIT_JS_ERROR));
        }
        let checks = self.shared.node.on("--check");
        // (node: the loader of ES modules refuses the option for its entry, `require` does not look at it)
        if goal == Goal::Module
            && path.is_some()
            && !checks
            && !self.shared.workers.is_worker()
            && self.shared.node.text("--input-type").is_some()
        {
            let text =
                "--input-type can only be used with string input via --eval, --print, or STDIN";
            self.shared
                .out
                .error_line(&format!("Error [ERR_INPUT_TYPE_NOT_ALLOWED]: {text}"));
            self.status = Some(EXIT_JS_ERROR);
            return Err(RtError::Js(EXIT_JS_ERROR));
        }
        let (file, name) = if path.is_none() && !checks && goal == Goal::Module {
            // node names `-e` code that runs as a module `[eval1]`.
            (EVAL_MODULE_NAME.to_string(), EVAL_MODULE_NAME.to_string())
        } else {
            (file, name)
        };
        match goal {
            // Eval and Detect became another goal above.
            Goal::Script | Goal::Eval | Goal::EvalCommonJs | Goal::Detect => {
                let compile = || ep9_frontend::compile_file(&source, FileKind::Script);
                let unit = if path.is_some() {
                    let code = FileCode {
                        form: Form::Script { strict: false },
                        types: None,
                        text: &source,
                    };
                    load::file_code(&cache_name, code, compile)
                } else {
                    load::count(what);
                    compile()
                };
                let unit = unit.map_err(|e| self.entry_compile_error(&file, &source, &e, false))?;
                Ok(EntryJob::Script { unit, file })
            }
            Goal::Cjs(format) => {
                let unit = if matches!(format, Format::Json | Format::Addon) {
                    None
                } else {
                    Some(
                        cjs::compile(&cache_name, &source, None)
                            .map_err(|e| self.entry_compile_error(&name, &source, &e, true))?,
                    )
                };
                Ok(self.cjs_entry(&name, real, format, unit))
            }
            Goal::Module => {
                if path.is_some() && self.shared.source_maps.is_on() {
                    self.shared.source_maps.loaded(&name, &source);
                }
                let types = || {
                    typescript::is(&name)
                        .then(|| self.shared.loader.borrow_mut().typescript.for_entry(&name))
                };
                let unit = match asked.and_then(|a| a.take_for(types)) {
                    Some(unit) => unit,
                    None if let Some(unit) = known => *unit,
                    None if path.is_some() => compile_file(&cache_name, &source, types())
                        .map_err(|e| self.entry_compile_error(&file, &source, &e, false))?,
                    None => {
                        load::count(what);
                        ep9_frontend::compile_file(&source, FileKind::Module)
                            .or_else(|e| match self.shared.node.takes_types() && is_syntax(&e) {
                                true => compile_types(&source).map_err(|_| e),
                                false => Err(e),
                            })
                            .map_err(|e| self.entry_compile_error(&file, &source, &e, false))?
                    }
                };
                let boot = line::boot_script()?;
                let wrap = load::host_code(
                    wrap_source(self.serve_main),
                    load::HostKind::TsModule,
                    |text| {
                        ep9_frontend::compile_typescript(
                            text,
                            ep9_frontend::Goal::Module,
                            ep9_bytecode::TsFlags::DEFAULT,
                            CompileOptions::default(),
                        )
                    },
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

    /// The text of `-e` or of stdin does not compile (`e`): node tries it once more without its types. `known`: its
    /// unit as an ES module.
    fn eval_types(
        &self,
        source: &str,
        goal: Goal,
        e: CodegenError,
        known: &mut Option<Box<ep9_bytecode::VerifiedUnit>>,
    ) -> Result<ep9_bytecode::VerifiedUnit, CodegenError> {
        if !is_syntax(&e) || !self.shared.node.takes_types() {
            return Err(e);
        }
        if let Ok(unit) = ep9_frontend::compile_typescript_script_with_completion(
            source,
            Strictness::Sloppy,
            ep9_bytecode::TsFlags::DEFAULT,
        ) {
            return Ok(unit);
        }
        if goal == Goal::Eval
            && !detect::is_module_syntax(&e)
            && ep9_frontend::check_early_errors(source, SourceOpts::module()).is_err()
        {
            *known = compile_types(source).ok().map(Box::new);
        }
        Err(e)
    }

    /// The job of a CommonJS (or JSON) entry `name` with its compiled wrapper.
    fn cjs_entry(
        &mut self,
        name: &str,
        real: Option<PathBuf>,
        format: Format,
        unit: Option<ep9_bytecode::VerifiedUnit>,
    ) -> EntryJob {
        let full = real.unwrap_or_else(|| PathBuf::from(name));
        let id = self
            .shared
            .loader
            .borrow_mut()
            .entry_node(name, full, format);
        EntryJob::Cjs { id, unit }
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
            // As a termination that JS sees in turn 0 (turn.rs): status 1, or the code of
            // `process.exit(n)` (RT call C1). No report: no JS was running.
            Stop::Terminated => {
                let s = self
                    .shared
                    .exit
                    .stop
                    .get()
                    .map_or(EXIT_JS_ERROR, ExitState::status);
                self.status = Some(s);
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

    /// The state that the host functions share.
    pub(crate) fn shared(&self) -> &Rc<Shared> {
        &self.shared
    }
}

impl Runtime {
    /// Closes every listener and connection, as the drop does: for an end of the run with no drop.
    pub(crate) fn close_sockets(&self) {
        self.remove_socket_files();
        self.shared.lp.close_sockets();
    }

    /// The close of a local server removes its file.
    fn remove_socket_files(&self) {
        if self.closes_handles() {
            self.shared.lp.socks(|net| net.remove_files());
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // (the host has its handlers of signals again)
        self.shared.signals.end();
        worker::stop_all(&self.shared);
        if !std::thread::panicking() {
            self.end_addons();
        }
        self.remove_socket_files();
        crate::node::addon::gone();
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
    /// The same with no syntax detection (`EntryKind::CommonJs`).
    EvalCommonJs,
    /// An ES module.
    Module,
    /// A CommonJS module, or a JSON file of the CommonJS loader (rule R4).
    Cjs(Format),
    /// A `.js` file with no type: node's syntax detection picks CommonJS or a module.
    Detect,
}

/// True for a syntax error (the errors that node's detection retries as a module).
/// The unit of an ES module with types that is no file.
fn compile_types(source: &str) -> Result<ep9_bytecode::VerifiedUnit, CodegenError> {
    ep9_frontend::compile_typescript(
        source,
        ep9_frontend::Goal::Module,
        ep9_bytecode::TsFlags::DEFAULT,
        CompileOptions::default(),
    )
}

fn is_syntax(e: &CodegenError) -> bool {
    matches!(e, CodegenError::Compile(CompileError::Syntax(_)))
}

/// Reads an entry file (UTF-8 only).
pub(crate) fn read_entry(path: &Path) -> Result<String, RtError> {
    let bytes = std::fs::read(path)
        .map_err(|e| RtError::Io(format!("cannot read {}: {e}", path.display())))?;
    if bytes.len() > buffer::MAX_STRING {
        let text = buffer::too_long_text();
        return Err(RtError::Io(format!("{}: {text}", path.display())));
    }
    String::from_utf8(bytes)
        .map_err(|_| RtError::Io(format!("{}: the file is not valid UTF-8", path.display())))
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
    let (at, kind, message) = compile_error_parts(file, e, cjs);
    match (e, kind) {
        (CodegenError::Internal(_), _) => format!("{at}internal BytecodeGen error: {message}"),
        (_, ErrorKind::RangeError) => format!("{at}RangeError: {message}"),
        _ => format!("{at}SyntaxError: {message}"),
    }
}

/// The place (`file:line:col: `), the kind and the message of a compile error of the entry.
fn compile_error_parts(file: &str, e: &CodegenError, cjs: bool) -> (String, ErrorKind, String) {
    let at = |p| at(file, p, cjs);
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            let first = errors.first();
            let message = first.message.to_string();
            (at(first.position), ErrorKind::SyntaxError, message)
        }
        CodegenError::Compile(CompileError::Range(r)) => {
            (at(r.position), ErrorKind::RangeError, r.message.to_string())
        }
        CodegenError::Unsupported(u) => {
            let message = format!("ep9 BytecodeGen v0 does not support {} yet", u.feature);
            (at(Some(u.position)), ErrorKind::SyntaxError, message)
        }
        CodegenError::Limit(m) => (at(None), ErrorKind::RangeError, m.to_string()),
        CodegenError::Internal(m) => (at(None), ErrorKind::Error, m.to_string()),
    }
}

/// What the isolate thread of [`spawn`] starts with.
pub(crate) struct Start {
    opts: RuntimeOptions,
    ahead: Option<Receiver<Ahead>>,
}

impl Start {
    /// The runtime of the run. Its turn 0 takes the unit folder and the entry from the other thread.
    pub(crate) fn runtime(self) -> Result<Runtime, RtError> {
        let mut rt = Runtime::new(self.opts)?;
        rt.ahead = self.ahead;
        Ok(rt)
    }
}

/// Runs `body` on a new thread, the isolate thread of a run with `opts`. Before it returns, this thread
/// opens units for that run ([`Ahead`]). [`run`] and the command line (`cli.rs`) both start here.
pub(crate) fn spawn<T: Send + 'static>(
    opts: RuntimeOptions,
    body: impl FnOnce(Start) -> T + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<T>> {
    let (work, ahead) = Ahead::plan(&opts);
    let thread = std::thread::Builder::new()
        .name("ep9rt-isolate".into())
        .stack_size(opts.stack_mib.saturating_mul(1 << 20));
    let thread = thread.spawn(move || body(Start { opts, ahead }))?;
    work.run();
    Ok(thread)
}

/// Runs `opts` on a new thread with a `stack_mib` MiB stack ([`Runtime::new`], then
/// [`Runtime::run_main`]) and gives the exit status. A runtime that cannot start gives its
/// error's status (its text goes to the output of `opts.stdio`); a panic gives 70.
pub fn run(opts: RuntimeOptions) -> u8 {
    let out = Out::from(opts.stdio.clone());
    let err = opts.stdio.clone();
    let worker = spawn(opts, move |start| match start.runtime() {
        Ok(mut rt) => rt.run_main(),
        Err(e) => {
            Out::from(err).error_line(&format!("ep9rt: {e}"));
            e.exit_status()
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

    // ---- W4-2: the network reactor with the VM turn host (tests R1-R3 of the plan) --------

    use std::io::{Read, Write};
    use std::net::{Shutdown, SocketAddr, TcpStream};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::net::{ByteHandler, ConnCx, ListenOptions};
    use crate::options::Stdio;

    const LIMIT: Duration = Duration::from_secs(30);

    /// Echoes every byte; closes its listener after the first connection.
    struct Echo;

    impl ByteHandler for Echo {
        fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
            cx.close_listener();
        }

        fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
            cx.write(input);
            input.len()
        }
    }

    fn opts(code: &str, buf: &Arc<Mutex<Vec<u8>>>) -> RuntimeOptions {
        RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(buf)),
            ..RuntimeOptions::default()
        }
    }

    fn text(buf: &Arc<Mutex<Vec<u8>>>) -> String {
        String::from_utf8(buf.lock().expect("the output").clone()).expect("UTF-8")
    }

    fn lo() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 0))
    }

    /// The time guard of a runtime test (the form of tests/turn.rs): after 30 s it terminates
    /// the isolate and wakes its loop, so the run ends with status 1. Dropping the sender ends
    /// it.
    fn guard(rt: &mut Runtime) -> mpsc::Sender<()> {
        let term = rt.isolate().terminate_handle();
        let waker = rt.waker();
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            if rx.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                eprintln!("time guard 30 s: terminate the runtime");
                term.terminate();
                waker.wake();
            }
        });
        tx
    }

    /// Runs `f` on a thread with a 64 MiB stack; the test thread reads its result with a 60 s
    /// limit.
    fn on_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let _ = tx.send(f());
            })
            .expect("a thread");
        rx.recv_timeout(2 * LIMIT)
            .expect("the runtime thread reports in 60 s")
    }

    /// A client thread: connects, runs `before`, writes `data` while a second thread reads,
    /// shuts its write side, reads to EOF (10 s read and write timeouts); reports on the
    /// channel.
    fn echo_client(
        addr: SocketAddr,
        data: Vec<u8>,
        before: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    ) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let run = || -> std::io::Result<Vec<u8>> {
                let s = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
                s.set_read_timeout(Some(Duration::from_secs(10)))?;
                s.set_write_timeout(Some(Duration::from_secs(10)))?;
                before()?;
                let mut r = s.try_clone()?;
                let reader = std::thread::spawn(move || {
                    let mut got = Vec::new();
                    r.read_to_end(&mut got).map(|_| got)
                });
                (&s).write_all(&data)?;
                s.shutdown(Shutdown::Write)?;
                reader
                    .join()
                    .map_err(|_| std::io::Error::other("the reader panicked"))?
            };
            let _ = tx.send(run());
        });
        rx
    }

    /// A1 EVAL-LAZY, the R2 probe: an inner function that BytecodeGen does not support throws at
    /// the eval in an eager runtime, and at the first call in a lazy one. The default of
    /// [`RuntimeOptions`] is `LazyEval::DEFAULT`.
    #[test]
    fn the_default_reaches_eval() {
        use ep9_frontend::LazyEval;

        let code = "let r = 'eager'; \
                    try { (0, eval)('function g() { class C { accessor x = 1 } }' + ' '.repeat(65536)); \
                          r = 'no error'; try { g() } catch (e) { r = 'lazy' } } catch (e) {} \
                    print(r);";
        let mut cases = vec![(None, LazyEval::DEFAULT)];
        cases.extend(LazyEval::ALL.map(|l| (Some(l), l)));
        for (set, l) in cases {
            let (status, out) = on_thread(move || {
                let buf = Arc::new(Mutex::new(Vec::new()));
                let mut o = opts(code, &buf);
                if let Some(l) = set {
                    o.lazy_eval = l;
                }
                let mut rt = Runtime::new(o).expect("a runtime");
                let _g = guard(&mut rt);
                (rt.run_main(), text(&buf))
            });
            let want = if l.eval_mode().is_some() {
                "lazy\n"
            } else {
                "eager\n"
            };
            assert_eq!((status, out.as_str()), (0, want), "{set:?}");
        }
    }

    /// R1, the e2e: JS timers run while the loop serves a socket; the run ends when both are
    /// done. The client connects, then sends only when the output has "timers done" (10 s
    /// limit), so the timers must run while the sockets are open (review B F7).
    #[test]
    fn net_echo_while_js_timers_run() {
        let data: Vec<u8> = (0..(64u32 << 10))
            .map(|i| (i * 7 + i / 251) as u8)
            .collect();
        let sent = data.clone();
        let (status, out, echoed) = on_thread(move || {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let code = "let n = 0; const t = setInterval(() => { if (++n === 3) { \
                        clearInterval(t); print('timers done'); } }, 5);";
            let mut rt = Runtime::new(opts(code, &buf)).expect("a runtime");
            let id = rt
                .shared()
                .lp
                .listen(ListenOptions::new(lo()), Box::new(Echo))
                .expect("listen");
            let addr = rt.shared().lp.local_addr(id).expect("an address");
            let out = Arc::clone(&buf);
            let client = echo_client(addr, sent, move || {
                let start = std::time::Instant::now();
                while !text(&out).contains("timers done") {
                    if start.elapsed() > Duration::from_secs(10) {
                        return Err(std::io::Error::other(
                            "the timers did not run while the sockets were open",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(())
            });
            let _g = guard(&mut rt);
            let status = rt.run_main();
            let echoed = client.recv_timeout(LIMIT).expect("the client reports");
            (status, text(&buf), echoed)
        });
        assert_eq!((status, out.as_str()), (0, "timers done\n"));
        let echoed = echoed.expect("the client");
        assert!(echoed == data, "the echo differs ({} bytes)", echoed.len());
    }

    /// R2: a termination from another thread ends a POLL that waits on a listener (the tokio
    /// park): status 1, at once.
    #[test]
    fn a_termination_ends_a_poll_that_waits_on_a_listener() {
        let (status, took) = on_thread(|| {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut rt = Runtime::new(opts("", &buf)).expect("a runtime");
            rt.shared()
                .lp
                .listen(ListenOptions::new(lo()), Box::new(Echo))
                .expect("listen");
            let term = rt.isolate().terminate_handle();
            let waker = rt.waker();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                term.terminate();
                waker.wake();
            });
            let _g = guard(&mut rt);
            let start = std::time::Instant::now();
            let status = rt.run_main();
            (status, start.elapsed())
        });
        assert_eq!(status, 1);
        assert!(took < Duration::from_secs(10), "{took:?}");
    }

    /// R3: timers, an immediate and a promise job make no IO runtime (no tokio cost).
    #[test]
    fn a_run_with_no_listen_makes_no_io_runtime() {
        let (status, out, started) = on_thread(|| {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let code = "setTimeout(() => print('t'), 1); setImmediate(() => print('i')); \
                        Promise.resolve().then(() => print('p'));";
            let mut rt = Runtime::new(opts(code, &buf)).expect("a runtime");
            let _g = guard(&mut rt);
            let status = rt.run_main();
            (status, text(&buf), rt.shared().lp.io_started())
        });
        let mut lines: Vec<&str> = out.lines().collect();
        lines.sort_unstable();
        assert_eq!((status, lines, started), (0, vec!["i", "p", "t"], false));
    }

    /// Runs `code` to its end with the test clock; gives its output and the isolate's GC counts.
    fn gcs_of(code: String) -> (String, ep9_heap::GcStats) {
        on_thread(move || {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut o = opts(&code, &buf);
            o.clock = ClockKind::Test;
            let mut rt = Runtime::new(o).expect("a runtime");
            let _g = guard(&mut rt);
            assert_eq!(rt.run_main(), 0);
            (text(&buf), rt.isolate().gc_stats())
        })
    }

    /// TURN-GC: 400 turns of about 100 KB. The budget GCs run between two of them (a quiet GC), and so do
    /// the GCs of a loop of immediates. A GC that an allocation asked for runs at the next poll, and that
    /// can come before the end of the turn: it depends on the bytes of a turn. So this takes 6 sizes and
    /// allows 1 of 8 GCs (measured with 48 sizes: 1 of 230).
    #[test]
    fn the_budget_gcs_of_a_loop_run_between_its_turns() {
        for (head, tail) in [
            (
                "let n = 0; const t = setInterval(() => {",
                "if (++n === 400) { clearInterval(t); print(n); } }, 5);",
            ),
            (
                "let n = 0; const f = () => {",
                "if (++n < 400) setImmediate(f); else print(n); }; f();",
            ),
        ] {
            let (mut all, mut quiet) = (0, 0);
            for size in (1600..1900).step_by(50) {
                let work = format!("for (let i = 0; i < 60; i++) 'x'.repeat({size} + i);");
                let (out, s) = gcs_of(format!("{head} {work} {tail}"));
                assert_eq!(out, "400\n");
                assert!(s.collections >= 3, "{s:?}");
                all += s.collections;
                quiet += s.quiet_collections;
            }
            assert!(
                (all - quiet) * 8 <= all,
                "{quiet} of {all} between two turns"
            );
        }
    }

    /// `Isolate::idle_trim_due` also speaks for the free blocks of the process (`ep9_mem`), and the other tests of
    /// this binary fill them at the same time. A build with debug assertions keeps none, so only there it is the
    /// answer of the heap alone.
    const HEAP_ALONE: bool = cfg!(debug_assertions);

    /// IDLE-TRIM: a turn that made a large heap, then a wait of 10 s: one full GC if the heap says that
    /// it is worth it, and none before a second is over. (What the GC gives back: `ep9_heap`,
    /// tests/sparse.rs.)
    #[test]
    fn a_long_wait_trims_the_heap() {
        let trimmed = |n: u32| {
            on_thread(move || {
                let code = format!(
                    "let k = []; for (let r = 0; r < 9; r++) {{ k = []; for (let i = 0; i < {n}; i++) \
                     k.push('x'.repeat(1600 + (i & 7))); }} k = null; setTimeout(() => {{}}, 900); \
                     setTimeout(() => print('end'), 11000);"
                );
                let buf = Arc::new(Mutex::new(Vec::new()));
                let mut o = opts(&code, &buf);
                o.clock = ClockKind::Test;
                let mut rt = Runtime::new(o).expect("a runtime");
                let _g = guard(&mut rt);
                rt.run_entry().expect("the entry");
                assert_eq!(rt.run_loop(RunMode::Once), LoopState::Alive);
                let due = rt.isolate().idle_trim_due();
                let before = rt.isolate().gc_stats().collections;
                assert_eq!(rt.run_loop(RunMode::Default), LoopState::Done);
                assert_eq!(text(&buf), "end\n");
                let s = rt.isolate().gc_stats();
                let trims = s.collections - before;
                assert!(trims <= u64::from(due), "{n}: {s:?}");
                if HEAP_ALONE {
                    assert_eq!(trims, u64::from(due), "{n}: {s:?}");
                    assert!(
                        !rt.isolate().idle_trim_due(),
                        "nothing is left to give back"
                    );
                }
                trims == 1
            })
        };
        let trims = [2_000, 3_000, 4_000, 5_000].map(trimmed);
        assert!(trims.contains(&true), "{trims:?}");
    }

    /// IDLE-TRIM with 36 MB alive, too much for a full GC in a wait: the pages that dead arrays left
    /// go to the OS, with no GC. (How many there are depends on when the last GC of the turn ran.)
    #[test]
    fn a_long_wait_gives_the_pages_of_large_cells_back() {
        let trimmed = |n: u32| {
            on_thread(move || {
                let code = format!(
                    "const live = []; for (let i = 0; i < 900; i++) live.push(new Uint8Array(4e4 + i)); \
                     for (let i = 0; i < {n}; i++) new Uint8Array(6e4 + i); setTimeout(() => {{}}, 900); \
                     setTimeout(() => print(live.length), 11000);"
                );
                let buf = Arc::new(Mutex::new(Vec::new()));
                let mut o = opts(&code, &buf);
                o.clock = ClockKind::Test;
                let mut rt = Runtime::new(o).expect("a runtime");
                let _g = guard(&mut rt);
                rt.run_entry().expect("the entry");
                assert_eq!(rt.run_loop(RunMode::Once), LoopState::Alive);
                let due = rt.isolate().idle_trim_due();
                let before = rt.isolate().gc_stats();
                assert_eq!(rt.run_loop(RunMode::Default), LoopState::Done);
                assert_eq!(text(&buf), "900\n");
                let after = rt.isolate().gc_stats();
                assert_eq!(after.collections, before.collections, "{n}");
                let gone = before.committed_bytes.saturating_sub(after.committed_bytes);
                let trimmed = gone > 8 << 20;
                assert!(due || !trimmed, "{n}: {gone}");
                assert!(!HEAP_ALONE || due == trimmed, "{n}: {gone}");
                trimmed
            })
        };
        let trims = [500, 700, 3_000].map(trimmed);
        assert!(trims.contains(&true), "{trims:?}");
    }

    /// PAGE-BUDGET, IDLE-TRIM: a heap with > 40 MiB of live small cells gets a 144 MiB GC budget, so
    /// an automatic GC frees > 72 MiB of small pages into the concurrent (or lazy) sweep right before
    /// the event loop parks. Even with `ClockKind::Test` (which checks `idle_trim_due` immediately,
    /// before the sweeper finishes), the loop schedules the idle trim, finishes/files the sweep at the
    /// deadline, releases the cached pages above 64 MiB with no GC, and does not stay due afterward.
    #[test]
    fn a_long_wait_gives_the_free_pages_of_a_large_budget_back() {
        use core::cell::Cell;
        use ep9_vm::{Args, Cx, JsResult, Local};

        std::thread_local! {
            static STOP_CHURN: Cell<bool> = const { Cell::new(false) };
        }
        fn stop_churn<'s>(
            _cx: &mut Cx<'s>,
            _this: Local<'s>,
            _args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            Ok(Local::boolean(STOP_CHURN.get()))
        }

        on_thread(move || {
            STOP_CHURN.set(false);
            // 12,000 live arrays of 500 elements (~48 MiB of old small-page cells -> 144 MiB S1 budget,
            // above the 32 MiB idle-GC ceiling so no idle GC runs). Each `step` allocates ~16 MiB of
            // dead small-page arrays until a full-budget GC fires, then arms an 11 s timer with no
            // further allocations so the loop parks immediately with > 100 MiB in the sweep/cache.
            let code = "\
                const live = [];\
                for (let i = 0; i < 12000; i++) live.push(new Array(500).fill(i));\
                let x = 0;\
                function step() {\
                  if (__stopChurn()) { setTimeout(() => print(live.length, x > 0), 11000); return; }\
                  for (let i = 0; i < 4000; i++) x += new Array(500).fill(i)[0];\
                  setImmediate(step);\
                }\
                setImmediate(step);";
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut o = opts(code, &buf);
            o.clock = ClockKind::Test;
            let mut rt = Runtime::new(o).expect("a runtime");
            let _g = guard(&mut rt);
            rt.isolate()
                .register_host_function("__stopChurn", 0, stop_churn);
            rt.run_entry().expect("the entry");
            let mut prev_gcs = rt.isolate().gc_stats().collections;
            let mut peak_before_gc = 0usize;
            for _ in 0..40 {
                assert_eq!(rt.run_loop(RunMode::Once), LoopState::Alive);
                let st = rt.isolate().gc_stats();
                if st.collections > prev_gcs {
                    prev_gcs = st.collections;
                    if peak_before_gc >= 140 << 20 {
                        STOP_CHURN.set(true);
                        break;
                    }
                    peak_before_gc = 0;
                } else {
                    peak_before_gc = peak_before_gc.max(st.committed_bytes);
                }
            }
            assert!(
                STOP_CHURN.get(),
                "expected a large-budget GC (peak_before_gc={peak_before_gc})"
            );
            // One last `Once` runs `step` with `__stopChurn() == true` and arms the 11 s timer.
            assert_eq!(rt.run_loop(RunMode::Once), LoopState::Alive);
            let before = rt.isolate().gc_stats();
            assert_eq!(rt.run_loop(RunMode::Default), LoopState::Done);
            assert_eq!(text(&buf), "12000 true\n");
            let after = rt.isolate().gc_stats();
            assert_eq!(after.collections, before.collections, "no GC in idle trim");
            let gone = before.committed_bytes.saturating_sub(after.committed_bytes);
            assert!(
                gone > 32 << 20,
                "expected idle trim to release > 32 MiB of swept small pages, released {gone} ({before:?} -> {after:?})"
            );
            if HEAP_ALONE {
                assert!(
                    !rt.isolate().idle_trim_due(),
                    "nothing is left to give back"
                );
            }
        });
    }

    /// Idle POLL waits release any kept lazy-eval parse state immediately via `VmHost::on_idle`
    /// (0 ms, without waiting for the worker's 2 s timeout), whereas non-blocking `setImmediate`
    /// keeps the parse state so the first call resumes from it. (`g`: the recognizer takes no text
    /// with a direct eval in a function, and only the full path keeps a parse state. Such a function
    /// does not compile alone, so its first call takes the whole text.)
    #[test]
    fn blocking_poll_releases_kept_parse_state_while_immediate_keeps_it() {
        use ep9_frontend::LazyEval;

        // Blocking wait (TestClock advances 10 ms immediately without sleeping, proving `on_idle`
        // — not the 2 s worker timeout — dropped the kept state).
        let timer_code = "(0, eval)('function g() { return eval(\"42\") }' + ' '.repeat(32768)); \
             setTimeout(() => print(g()), 10);";
        let (status, out, counts) = on_thread(move || {
            let before = ep9_frontend::keep_counts();
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut o = opts(timer_code, &buf);
            o.clock = ClockKind::Test;
            o.lazy_eval = LazyEval::On;
            let mut rt = Runtime::new(o).expect("a runtime");
            let _g = guard(&mut rt);
            let status = rt.run_main();
            let after = ep9_frontend::keep_counts();
            (
                status,
                text(&buf),
                (
                    after.parked - before.parked,
                    after.resumed - before.resumed,
                    after.dropped - before.dropped,
                ),
            )
        });
        assert_eq!((status, out.as_str(), counts), (0, "42\n", (1, 0, 1)));

        // Non-blocking poll (setImmediate -> timeout == 0): `on_idle` does not run, so the
        // immediate callback resumes from the kept parse state.
        let imm_code = "(0, eval)('function g() { return eval(\"42\") }' + ' '.repeat(32768)); \
             setImmediate(() => print(g()));";
        let (status, out, counts) = on_thread(move || {
            let before = ep9_frontend::keep_counts();
            let buf = Arc::new(Mutex::new(Vec::new()));
            let mut o = opts(imm_code, &buf);
            o.clock = ClockKind::Test;
            o.lazy_eval = LazyEval::On;
            let mut rt = Runtime::new(o).expect("a runtime");
            let _g = guard(&mut rt);
            let status = rt.run_main();
            let after = ep9_frontend::keep_counts();
            (
                status,
                text(&buf),
                (
                    after.parked - before.parked,
                    after.resumed - before.resumed,
                    after.dropped - before.dropped,
                ),
            )
        });
        assert_eq!((status, out.as_str(), counts), (0, "42\n", (1, 1, 0)));
    }
}
