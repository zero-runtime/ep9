//! The per-thread state of a runtime. A host function is a plain fn pointer with no captured
//! state (`HostFn`), so it reaches the loop, the loader and the output through this thread-local.
//! It holds no JS value (rule G-1; H40 rule 3), and no borrow of it lives across a call into JS
//! (rule G-5; H40 rule 12): the loop and the loader borrow their own state inside each call only. A build
//! with debug assertions tests it each time Rust starts bytecode ([`nothing_held`]).
//!
//! Rule A-1: one runtime per thread. [`install`] fails while one is installed; the runtime's
//! drop removes it (HH-8, a host data slot on the isolate, would replace this thread-local).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use ep9_vm::TerminateHandle;

use crate::error::RtError;
use crate::loop_::Loop;
use crate::module::Loader;
use crate::options::Stdio;

/// What the host functions of a runtime share.
pub(crate) struct Shared {
    pub(crate) lp: Loop,
    pub(crate) loader: Rc<RefCell<Loader>>,
    pub(crate) out: Out,
    /// The groups, counters and timers of `console` (`node/console_state.rs`).
    pub(crate) console: crate::node::console_state::State,
    /// The process facts that `process` shows (stage 3).
    pub(crate) proc: ProcInfo,
    /// The options of node's command line (`cli/node.rs`).
    pub(crate) node: std::sync::Arc<crate::cli::NodeOptions>,
    /// The modules of `-r` run now (`module.isPreloading`).
    pub(crate) preloading: std::cell::Cell<bool>,
    /// The program, if it came over stdin (`runtime/line.rs`).
    pub(crate) stdin_text: std::cell::OnceCell<String>,
    /// The exit codes of the run (stage 3; RT call C1).
    pub(crate) exit: ExitState,
    /// The isolate's terminate handle: `process.exit` stops the running JS with it.
    pub(crate) terminate: TerminateHandle,
    /// False: `process.nextTick` pushed nothing since a turn found the nextTick list (`K.ticks`)
    /// empty, so a request turn does not read the list. An entry that JS code writes to `K.ticks`
    /// itself does not set it: the next turn of another kind finds that one.
    pub(crate) ticks_maybe: Cell<bool>,
    /// A tick of the nextTick list threw in this turn, also if an `uncaughtException` listener took
    /// it (`turn.rs`: node ends the pass over the messages of a port then).
    pub(crate) tick_threw: Cell<bool>,
    /// The message ports (`node/worker_threads.rs`).
    pub(crate) threads: crate::node::worker_threads::State,
    /// The worker threads of this runtime, and what it is itself if it is one (`node/worker.rs`).
    pub(crate) workers: crate::node::worker::State,
    pub(crate) gc_log: crate::node::v8::GcLog,
    /// The histograms, the observers and the times of `node:perf_hooks`.
    pub(crate) perf: crate::node::perf_hooks::State,
    /// The patterns of `path.matchesGlob`, and the walks of `fs.glob`.
    pub(crate) globs: crate::node::fs::Globs,
    /// The lines that show the place of the error that ends the program, for its report
    /// (`module::place_of`).
    pub(crate) uncaught_place: RefCell<Option<String>>,
    /// The form of node's command line: what its report has in the place of the stack.
    pub(crate) uncaught_shown: RefCell<Option<Shown>>,
    /// The lines of its frames, if a `prepareStackTrace` of the program made a `stack` that is no string.
    pub(crate) uncaught_lines: RefCell<Option<String>>,
    /// The source maps of the program (`node/source_map/cache.rs`).
    pub(crate) source_maps: crate::node::source_map::cache::SourceMaps,
    /// The compiled units of `vm.Script` objects (`node/vm/`; Rust data by id, rule G-8).
    pub(crate) vm: RefCell<crate::node::vm::Units>,
    /// The contexts of `node:vm` (`node/vm/memory.rs`).
    pub(crate) vm_contexts: crate::node::vm::Contexts,
    /// The URLPatterns (`web/url_pattern.rs`; Rust data by id, rule G-8: the slab of research
    /// 38 section 7, decision 4, while HH-8 is not built).
    pub(crate) patterns: RefCell<crate::web::Patterns>,
    /// The HTTP servers of `Ep9.serve` (`serve.rs`; R40 W4-4): empty until the first one.
    pub(crate) serve: crate::serve::State,
    /// The places, numbers and warnings of the timers (`node/timers.rs`).
    pub(crate) timers: crate::node::timers::State,
    /// The async ids, and how many hooks of `node:async_hooks` are on (`node/async_hooks/scope.rs`).
    pub(crate) hooks: crate::node::async_hooks::scope::State,
    /// What Rust knows of `node:diagnostics_channel`.
    pub(crate) channels: crate::node::diagnostics_channel::State,
    /// The tests of `node:test` (`node/test_runner/`).
    pub(crate) tests: crate::node::test_runner::State,
    /// The open files of `node:fs` by their numbers (`node/fs/files.rs`).
    pub(crate) files: crate::node::Files,
    /// True once `node:module` is open: the program can have changed a step of `require`
    /// (`module/class.rs`).
    pub(crate) module_class: Cell<bool>,
    /// True once the code of `module.registerHooks` is loaded: a hook can be there.
    pub(crate) module_hooks: Cell<bool>,
    /// The entry, while no one has its module object (`module/cjs.rs`).
    pub(crate) late_main: RefCell<Option<crate::module::cjs::LateMain>>,
    /// The standard streams (`node/stdio.rs`).
    pub(crate) stdio: crate::node::stdio::State,
    /// The children of `node:child_process` that run beside the program (`node/child/watch.rs`).
    pub(crate) children: crate::node::Children,
    /// The open folders of `node:fs` by their numbers (`node/fs/dir.rs`).
    pub(crate) dirs: crate::node::Dirs,
    /// The signals that `process` listens to (`node/signals.rs`).
    pub(crate) signals: crate::node::signals::State,
    /// The watched files and folders of `fs.watch` (`watch.rs`).
    pub(crate) watches: crate::watch::Watches,
    /// The trees of the recursive watchers (`node/fs/watcher/tree.rs`).
    #[cfg(target_os = "linux")]
    pub(crate) trees: crate::node::Trees,
    /// The questions of `node:dns` whose answers did not come yet (`node/dns.rs`).
    pub(crate) dns: crate::node::dns::State,
    /// The keys, ciphers and jobs of `node:crypto` (`node/crypto/native.rs`).
    pub(crate) crypto: crate::node::crypto::native::State,
    /// The codecs of `node:zlib` by the ids that their handles have (`node/zlib/handle.rs`).
    pub(crate) zlib: crate::node::zlib::State,
    /// The parsers of `node:http` by their numbers (`node/http/parser.rs`).
    pub(crate) http: crate::node::http::State,
    /// The contexts of `node:tls` by the ids that their objects have (`node/tls/context.rs`).
    pub(crate) tls: crate::node::tls::State,
    /// Shared `net.BlockList` rule tables (`node/net/blocklist.rs`).
    pub(crate) block_lists: crate::node::net::BlockLists,
    /// The bytecode units and the `--load-stats` state (`load.rs`; R40 W3-3).
    pub(crate) units: crate::load::Units,
    /// The native addons (`node/addon.rs`).
    pub(crate) addons: crate::node::addon::State,
    /// The debugger endpoint of `--inspect` (`inspect/`): empty with no such flag.
    pub(crate) inspect: std::cell::OnceCell<Rc<crate::inspect::Endpoint>>,
}

/// An uncaught value, for the report of node's command line.
pub(crate) struct Shown {
    /// `util.inspect` of it.
    pub(crate) text: String,
    /// The place of the `throw`.
    pub(crate) at: Option<ep9_vm::SourceLocation>,
    pub(crate) is_error: bool,
}

/// The facts of the process that `process` and `node:os` show. Rust data only (rule G-1).
pub(crate) struct ProcInfo {
    /// `process.argv`: the executable, the entry file (absolute; none for `[eval]` code), then
    /// the program's arguments.
    pub(crate) argv: Vec<String>,
    /// The program is a text of the command line (`-e`, `-p`).
    pub(crate) is_eval: bool,
    /// `process.execPath`.
    pub(crate) exec_path: String,
    /// `process.cwd()`: `RuntimeOptions::cwd` (absolute), or the current directory at start; then what
    /// `process.chdir` set.
    pub(crate) cwd: Cwd,
    /// `process.title`, if the program set one.
    pub(crate) title: RefCell<Option<String>>,
    /// The time origin of `process.hrtime`.
    pub(crate) start: Instant,
}

/// The current directory of a runtime: a `PathBuf` that [`Cwd::set`] changes, also for the workers of the
/// runtime. Each different value stays in memory until the process ends, once, so a borrow of an old one is good
/// after a change.
pub(crate) struct Cwd {
    /// The value that this thread has seen, and its number.
    now: Cell<&'static PathBuf>,
    seen: Cell<u64>,
    /// Fixed directory during a Windows `node:fs` async call.
    fixed: Cell<Option<&'static PathBuf>>,
    folder: Arc<Folder>,
}

/// The current directory of a program: its runtimes, one on each thread, share it.
pub(crate) struct Folder {
    /// The number of the value: it grows with each change.
    changes: AtomicU64,
    /// The value, and every value of [`Cwd::set`].
    values: Mutex<(&'static PathBuf, BTreeSet<&'static PathBuf>)>,
}

impl Folder {
    fn lock(&self) -> MutexGuard<'_, (&'static PathBuf, BTreeSet<&'static PathBuf>)> {
        // A panic on another thread leaves the values whole.
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Cwd {
    pub(crate) fn new(dir: PathBuf) -> Cwd {
        let dir: &'static PathBuf = Box::leak(Box::new(dir));
        Cwd::of(Arc::new(Folder {
            changes: AtomicU64::new(0),
            values: Mutex::new((dir, BTreeSet::new())),
        }))
    }

    /// The directory of a worker.
    pub(crate) fn of(folder: Arc<Folder>) -> Cwd {
        let (now, seen) = {
            let values = folder.lock();
            (values.0, folder.changes.load(Ordering::Acquire))
        };
        Cwd {
            now: Cell::new(now),
            seen: Cell::new(seen),
            fixed: Cell::new(None),
            folder,
        }
    }

    /// For [`Cwd::of`] on another thread.
    pub(crate) fn folder(&self) -> Arc<Folder> {
        Arc::clone(&self.folder)
    }

    pub(crate) fn set(&self, dir: PathBuf) {
        let mut values = self.folder.lock();
        let dir = values.1.get(&dir).copied().unwrap_or_else(|| {
            let new: &'static PathBuf = Box::leak(Box::new(dir));
            values.1.insert(new);
            new
        });
        values.0 = dir;
        self.folder.changes.fetch_add(1, Ordering::Release);
    }
}

impl Cwd {
    /// The value now.
    pub(crate) fn now(&self) -> &'static PathBuf {
        let changes = self.folder.changes.load(Ordering::Acquire);
        if changes != self.seen.get() {
            // (a change behind this read has a larger number: the next read sees it)
            self.now.set(self.folder.lock().0);
            self.seen.set(changes);
        }
        self.now.get()
    }

    /// The version counter of the directory, or `None` while fixed by an fs call.
    pub(crate) fn version(&self) -> Option<u64> {
        if self.fixed.get().is_some() {
            return None;
        }
        Some(self.folder.changes.load(Ordering::Acquire))
    }

    /// This runtime sees `dir`, and no change, until `None` comes: a call that keeps the directory that it had
    /// before (`node:fs` on Windows).
    #[cfg(windows)]
    pub(crate) fn fix(&self, dir: Option<&'static PathBuf>) {
        self.fixed.set(dir);
    }
}

impl std::ops::Deref for Cwd {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        self.fixed.get().unwrap_or_else(|| self.now())
    }
}

impl PartialEq<Cwd> for PathBuf {
    fn eq(&self, other: &Cwd) -> bool {
        self == &**other
    }
}

/// The exit codes of a run. `exit_code` is `process.exitCode`; `stop` is the code of a
/// `process.exit(n)` call that terminated the isolate (RT call C1: it is stored before the
/// termination, so n wins over the status 1 of a termination). `exit_emitted` is node's
/// `process._exiting`: the `exit` event runs at most once.
#[derive(Default)]
pub(crate) struct ExitState {
    pub(crate) exit_code: Cell<Option<i32>>,
    pub(crate) stop: Cell<Option<i32>>,
    pub(crate) exit_emitted: Cell<bool>,
    /// The warnings of `--unhandled-rejections=warn` so far.
    pub(crate) rejections: Cell<u32>,
    /// The program took `process._fatalException` away: the parent of a worker gets no error.
    pub(crate) no_handler: Cell<bool>,
}

impl ExitState {
    /// The status of a run that ended with `code` (an exit code, any i32): its low 8 bits, as
    /// the operating system keeps them (node: `process.exit(256)` is 0, `-1` is 255).
    pub(crate) fn status(code: i32) -> u8 {
        code.to_le_bytes()[0]
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

/// Makes `shared` the runtime of this thread; [`RtError::ThreadTaken`] if one is there.
pub(crate) fn install(shared: Rc<Shared>) -> Result<(), RtError> {
    CURRENT.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_some() {
            return Err(RtError::ThreadTaken);
        }
        *c = Some(shared);
        Ok(())
    })
}

/// True while this thread has a runtime.
pub(crate) fn taken() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}

/// Removes the runtime of this thread (its drop).
pub(crate) fn uninstall() {
    // Take it out first: the drop of `Shared` then runs with no borrow of the cell.
    let old = CURRENT.with(|c| c.borrow_mut().take());
    drop(old);
}

/// The runtime of this thread. The borrow of the cell ends before this returns.
pub(crate) fn current() -> Option<Rc<Shared>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Runs `f` with a shared borrow of the current runtime without cloning its `Rc`.
/// `f` must not re-enter JS or borrow `CURRENT`.
pub(crate) fn with_current<R>(f: impl FnOnce(&Shared) -> R) -> Option<R> {
    CURRENT.with(|c| c.borrow().as_deref().map(f))
}

impl Shared {
    /// The cells of `Shared` itself that are borrowed now, by name. A new cell gets a line here. The cells in
    /// its parts (`timers`, `files`, `stdio`, `serve`, `workers`, `children`, ..) and the thread-locals of
    /// single modules are not tested yet.
    #[cfg(debug_assertions)]
    fn held(&self) -> Vec<&'static str> {
        fn is_held<T>(c: &RefCell<T>) -> bool {
            c.try_borrow_mut().is_err()
        }
        let cells = [
            ("loader", is_held(&self.loader)),
            ("uncaught_place", is_held(&self.uncaught_place)),
            ("uncaught_shown", is_held(&self.uncaught_shown)),
            ("uncaught_lines", is_held(&self.uncaught_lines)),
            ("vm", is_held(&self.vm)),
            ("patterns", is_held(&self.patterns)),
            ("late_main", is_held(&self.late_main)),
            ("proc.title", is_held(&self.proc.title)),
            ("source_maps", self.source_maps.is_held()),
            ("http", self.http.is_held()),
        ];
        cells
            .into_iter()
            .filter_map(|(name, held)| held.then_some(name))
            .collect::<Vec<&'static str>>()
    }
}

/// H40 rule 12, tested each time Rust starts bytecode or T1 code on this thread (`ep9_vm` `set_entry_check`): JS can
/// enter each host function again, and a second borrow of a held cell is a panic, which ends the program in a
/// release build.
#[cfg(debug_assertions)]
pub(crate) fn nothing_held() {
    let held = CURRENT.with(|c| match c.try_borrow() {
        Ok(c) => c.as_ref().map(|s| s.held()).unwrap_or_default(),
        Err(_) => vec!["CURRENT"],
    });
    assert!(
        held.is_empty(),
        "H40 rule 12: a borrow lives across a call into JS: {held:?}"
    );
}

/// Where `print` and the error reports go ([`Stdio`]).
pub(crate) enum Out {
    Inherit,
    Capture(Arc<Mutex<Vec<u8>>>),
}

impl From<Stdio> for Out {
    fn from(s: Stdio) -> Out {
        match s {
            Stdio::Inherit => Out::Inherit,
            Stdio::Capture(buf) => Out::Capture(buf),
        }
    }
}

impl Out {
    /// `print` output. A closed stdout (`ep9rt x.js | head -1`) is not a JS error.
    pub(crate) fn print(&self, bytes: &[u8]) {
        match self {
            Out::Inherit => {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(bytes);
                // (std keeps a line that has no end yet; node writes it at once)
                if bytes.last() != Some(&b'\n') {
                    let _ = out.flush();
                }
            }
            Out::Capture(buf) => buf
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes),
        }
    }

    /// Bytes for stderr (`process.stderr.write`, `console.error`): stdout is flushed first, so
    /// the 2 streams keep the order of the writes in a terminal.
    pub(crate) fn print_err(&self, bytes: &[u8]) {
        match self {
            Out::Inherit => {
                let _ = std::io::stdout().flush();
                let _ = std::io::stderr().lock().write_all(bytes);
            }
            Out::Capture(buf) => buf
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes),
        }
    }

    /// One report line (an uncaught error): stdout is flushed first, as the ep9 CLI does.
    pub(crate) fn error_line(&self, text: &str) {
        match self {
            Out::Inherit => {
                let _ = std::io::stdout().flush();
                // (one write: a line of another thread does not come before the line end)
                let _ = std::io::stderr()
                    .lock()
                    .write_all(format!("{text}\n").as_bytes());
            }
            Out::Capture(buf) => {
                let mut b = buf.lock().unwrap_or_else(PoisonError::into_inner);
                b.extend_from_slice(text.as_bytes());
                b.push(b'\n');
            }
        }
    }

    pub(crate) fn flush(&self) {
        if let Out::Inherit = self {
            let _ = std::io::stdout().flush();
        }
    }

    /// The buffer of a captured output. For the streams of the process: `None`, after the text that
    /// waits in std's buffer went out, so that a write to the file itself comes behind it (`Err`: the
    /// write of that text failed).
    pub(crate) fn captured(&self) -> std::io::Result<Option<&Mutex<Vec<u8>>>> {
        match self {
            Out::Inherit => std::io::stdout().flush().map(|()| None),
            Out::Capture(buf) => Ok(Some(buf)),
        }
    }
}
