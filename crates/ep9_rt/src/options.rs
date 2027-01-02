//! The options of a runtime (lane L5 design section 4).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ep9_frontend::LazyEval;
use ep9_heap::HeapConfig;
use ep9_vm::{Dispatch, ExecOptions, IsolateConfig};

use crate::cli::NodeOptions;
use crate::inspect::InspectOptions;
use crate::load::UnitFolder;
use crate::node::TestOptions;

/// The settings of one [`Runtime`](crate::Runtime). [`Default`] gives the values of the ep9
/// CLI: the build's default [`ExecOptions`], the default heap and dispatch, a 64 MiB isolate
/// stack, an empty classic script, stdout and stderr, and the monotonic clock.
#[derive(Clone, Debug)]
pub struct RuntimeOptions {
    /// The execution options from the caller. `ep9_rt` names no preset and reads no mode name
    /// (H40 rule 6): it passes this value to `Isolate::new_with`.
    pub exec: ExecOptions,
    pub heap: HeapConfig,
    pub dispatch: Dispatch,
    /// `IsolateConfig::feedback_threshold`.
    pub feedback_threshold: u32,
    /// The lazy compiler hooks of the isolate (A1 EVAL-LAZY): when the inner functions of eval
    /// code and of `Function()` bodies compile. No execution mode: a program sees it only in R2,
    /// an unsupported construct that throws at the first call, not at the eval.
    pub lazy_eval: LazyEval,
    /// The same for the files of the program: which modules and scripts compile only the
    /// functions that run (`ep9_frontend::set_lazy_files`). A program sees nothing of it. Off
    /// when `lazy_eval` is off, and with `units`: a unit file has every function.
    pub lazy_files: LazyEval,
    /// The native stack of the isolate thread that [`run`](crate::run) spawns, in MiB.
    pub stack_mib: usize,
    pub entry: Entry,
    /// The arguments of the program: `process.argv` from index 2 on (index 1 for `[eval]`
    /// code), as node.
    pub argv: Vec<String>,
    /// The directory that relative entry paths and the imports of `[eval]` code start from.
    /// `None`: the current directory of the process. A relative path is taken from the current
    /// directory of the process once, when the runtime starts.
    pub cwd: Option<PathBuf>,
    pub stdio: Stdio,
    pub clock: ClockKind,
    /// The default-export rule (R40 MD-8; `ep9rt --port <N>`): when the default export of an ES
    /// module file entry is an object or a function with a `fetch` function, the runtime serves
    /// it on 127.0.0.1 at this port (0: the OS picks one) after the entry ran. `None`: no rule.
    pub port: Option<u16>,
    /// The bytecode units of the program's ES module files (`ep9 run --unit-dir`; `load.rs`).
    /// `None`: every file is compiled.
    pub units: Option<UnitFolder>,
    /// `--load-stats`: the counts of the compiles and the units on stderr, after turn 0 and at the
    /// end ([`crate::load::stats_text`]).
    pub load_stats: bool,
    /// `--facts-out`: at the end of the run [`crate::cli::run_opts`] writes what the main thread did into this
    /// file (`ep9_vm::abi::export_all_facts`), for `ep9c build --facts`. The binary gives an `exec` that
    /// records.
    pub facts_out: Option<PathBuf>,
    /// `--debug-stress` (a test mode, not in the usage text): `Isolate::debug_stress`.
    pub debug_stress: bool,
    /// `process.dlopen` and `require` of a `.node` file load native code. Off by default: only the user of
    /// a program can say that it may run code outside the engine (`ep9 run` says it; `--no-addons` takes it
    /// back). It does nothing in a build with no feature `napi`.
    pub addons: bool,
    /// An exception in a callback of a thread-safe function of an addon below Node-API version 10 is an uncaught
    /// exception, not a warning (`--force-node-api-uncaught-exceptions-policy`).
    pub addon_errors: bool,
    /// `--enable-source-maps`: a stack shows the places of the source that a `sourceMappingURL` comment names, from
    /// the start on (`process.setSourceMapsEnabled(true)` does it later). A worker has it too.
    pub source_maps: bool,
    /// `--inspect`, `--inspect-brk`: listen for a debugger. `None`: no endpoint.
    pub inspect: Option<InspectOptions>,
    /// The flags of `node:test` (`--test`, `--test-only`, ..).
    pub tests: TestOptions,
    /// The options of node's command line (`cli/node.rs`). Empty: node with no option.
    pub node: Arc<NodeOptions>,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        RuntimeOptions {
            exec: ExecOptions::default(),
            heap: HeapConfig::default(),
            dispatch: Dispatch::DEFAULT,
            feedback_threshold: IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD,
            lazy_eval: LazyEval::DEFAULT,
            lazy_files: LazyEval::FILES,
            stack_mib: 64,
            entry: Entry::Eval {
                code: String::new(),
                kind: EntryKind::Script,
            },
            argv: Vec::new(),
            cwd: None,
            stdio: Stdio::Inherit,
            clock: ClockKind::Monotonic,
            port: None,
            units: None,
            load_stats: false,
            facts_out: None,
            debug_stress: false,
            addons: false,
            addon_errors: false,
            source_maps: false,
            inspect: None,
            tests: TestOptions::default(),
            node: Arc::default(),
        }
    }
}

impl RuntimeOptions {
    /// What `lazy_files` comes to with the other options. With a debugger a file is whole: a unit with
    /// stubs is no script for it (`register` in `ep9_vm/src/debug/mod.rs`). Facts are of whole files too: a unit
    /// with stubs has another hash than the one of `ep9c`.
    pub(crate) fn files_mode(&self) -> LazyEval {
        let whole = self.lazy_eval == LazyEval::Off
            || self.units.is_some()
            || self.inspect.is_some()
            || self.facts_out.is_some()
            || self.debug_stress;
        if whole {
            LazyEval::Off
        } else {
            self.lazy_files
        }
    }
}

/// What the runtime runs first (turn 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A file in the format of rule R4 (lane L5 design 7.2; node's rule for `node <file>`):
    /// `.mjs` an ES module, `.cjs` CommonJS, `.json` a JSON module of the CommonJS loader, and
    /// `.js` by the `type` field of the nearest `package.json`: `"module"` an ES module,
    /// `"commonjs"` CommonJS. A `.js` file with no `type`, and a file with no extension, is
    /// CommonJS unless its syntax is ES module syntax (node's syntax detection, stage 3: it does
    /// not compile as CommonJS and compiles as a module). A file with any other extension is
    /// CommonJS.
    File(PathBuf),
    /// A file that runs as a module whatever its extension (`ep9rt --module <file>`).
    Module(PathBuf),
    /// A file that runs as a classic script whatever its extension (`ep9rt --script <file>`;
    /// the stage 1 form of a file and the form of the ep9 CLI).
    Script(PathBuf),
    /// `--test`: the files that the patterns in `RuntimeOptions::argv` name (none: those with the names of tests).
    Tests,
    /// Source text, named `[eval]` in locations and stack traces.
    Eval { code: String, kind: EntryKind },
    /// The text of stdin up to its end, named `[stdin]`, as node's form of `-e` code.
    Stdin,
}

/// The goal of `[eval]` source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A classic script.
    Script,
    /// An ES module.
    Module,
    /// node's form of `-e` code: a classic script with the CommonJS names `require`, `module`,
    /// `exports`, `__filename` (`[eval]`) and `__dirname` (`.`) on the global object; `require`
    /// resolves from the cwd. Code that does not compile as CommonJS and compiles as a module
    /// runs as an ES module named `[eval1]` (node's syntax detection, stage 3).
    Auto,
    /// The same with no syntax detection (`--input-type=commonjs`).
    CommonJs,
}

/// Where `print` output and the error reports go.
#[derive(Clone, Debug)]
pub enum Stdio {
    /// The process stdout (`print`) and stderr (the error reports).
    Inherit,
    /// One buffer for both, in the order of the writes (tests).
    Capture(Arc<Mutex<Vec<u8>>>),
}

/// The clock of the timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockKind {
    /// Real time (`std::time::Instant`).
    Monotonic,
    /// Virtual time for tests: it starts at 0, and when the loop would wait for the next
    /// timer, the clock moves to that timer's due time at once.
    Test,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_cli_values() {
        let o = RuntimeOptions::default();
        assert_eq!(o.exec, ExecOptions::default());
        assert_eq!(o.dispatch, Dispatch::DEFAULT);
        assert_eq!(
            o.feedback_threshold,
            IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD
        );
        assert_eq!(o.lazy_eval, LazyEval::DEFAULT);
        assert_eq!(o.stack_mib, 64);
        assert_eq!(o.heap.gc_stress, 0);
        assert_eq!(
            o.entry,
            Entry::Eval {
                code: String::new(),
                kind: EntryKind::Script
            }
        );
        assert!(o.argv.is_empty());
        assert_eq!(o.cwd, None);
        assert!(matches!(o.stdio, Stdio::Inherit));
        assert_eq!(o.clock, ClockKind::Monotonic);
        assert_eq!(o.port, None);
        assert!(o.units.is_none());
        assert!(!o.load_stats);
        assert_eq!(o.inspect, None);
    }

    #[test]
    fn debug_stress_forces_whole_files() {
        let mut o = RuntimeOptions {
            lazy_files: LazyEval::Force,
            ..RuntimeOptions::default()
        };
        assert_eq!(o.files_mode(), LazyEval::Force);
        o.debug_stress = true;
        assert_eq!(o.files_mode(), LazyEval::Off);
    }
}
