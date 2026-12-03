//! The options of a runtime (lane L5 design section 4).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ep9_heap::HeapConfig;
use ep9_vm::{Dispatch, ExecOptions, IsolateConfig};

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
    /// The native stack of the isolate thread that [`run`](crate::run) spawns, in MiB.
    pub stack_mib: usize,
    pub entry: Entry,
    /// The arguments of the program. Stage 1 keeps them; `process.argv` comes in stage 3.
    pub argv: Vec<String>,
    /// The directory that relative entry paths and the imports of `[eval]` code start from.
    /// `None`: the current directory of the process. A relative path is taken from the current
    /// directory of the process once, when the runtime starts.
    pub cwd: Option<PathBuf>,
    pub stdio: Stdio,
    pub clock: ClockKind,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        RuntimeOptions {
            exec: ExecOptions::default(),
            heap: HeapConfig::default(),
            dispatch: Dispatch::DEFAULT,
            feedback_threshold: IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD,
            stack_mib: 64,
            entry: Entry::Eval {
                code: String::new(),
                kind: EntryKind::Script,
            },
            argv: Vec::new(),
            cwd: None,
            stdio: Stdio::Inherit,
            clock: ClockKind::Monotonic,
        }
    }
}

/// What the runtime runs first (turn 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A file. A `.mjs` file runs as a module, any other file as a classic script (rule R4 of
    /// stage 1: there is no `package.json` reader yet).
    File(PathBuf),
    /// A file that runs as a module whatever its extension (`ep9rt --module <file>`).
    Module(PathBuf),
    /// Source text, named `[eval]` in locations and stack traces.
    Eval { code: String, kind: EntryKind },
}

/// The goal of `[eval]` source text. Stage 2 adds `Auto` (the format by rule R4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Script,
    Module,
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
    }
}
