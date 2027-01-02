//! Child processes: their start, their signals and their end, for `node:child_process` of `ep9_rt`.
//! (The bytes of their pipes: `ep9_os::pipe`.)
//!
//! ```text
//!  the thread of the caller                    a thread that waits
//!    start(program, slots) ─► Child, and our ends of its pipes
//!    Child::watch() ─────────────────────────► Watch::wait(): returns at the end of the child and
//!                                              leaves its status in the system
//!    (told by a message) Child::try_end ─► the status, and the process is gone from the system
//! ```
//!
//! So one thread alone takes the status, and until it does so the id of the child belongs to no other
//! process: a signal of that thread can hit no stranger.
//!
//! [`prepare`] comes before the first child of the process.

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

use std::fs::File;
use std::io::Result;
use std::process::ExitStatus;
use std::sync::Once;

#[cfg(unix)]
pub use sys::replace;
pub use sys::{Program, given, start};
#[cfg(windows)]
pub use sys::{connection, given_count};

/// The end of a pipe of a child that this process has.
#[cfg(unix)]
pub type End = std::os::fd::OwnedFd;
/// The end of a pipe of a child that this process has: it takes overlapped calls.
#[cfg(windows)]
pub type End = std::os::windows::io::OwnedHandle;

/// What a child has as one of its descriptors.
#[derive(Debug)]
pub enum Slot {
    /// A new pipe; this process has the other end. The child reads from number 0, and writes to the others.
    Pipe,
    Null,
    /// The descriptor of this process with the same number.
    Inherit,
    File(File),
    /// Nothing: the number is free. (The numbers 0 to 2 get [`Slot::Null`].)
    Nothing,
}

/// A child that runs, and the ends of its pipes.
#[derive(Debug)]
pub struct Started {
    pub child: Child,
    /// One for each slot; `None`: that one is no [`Slot::Pipe`].
    pub pipes: Vec<Option<End>>,
}

/// A child of this process.
#[derive(Debug)]
pub struct Child(sys::Child);

impl Child {
    pub fn id(&self) -> u32 {
        self.0.id()
    }

    /// Sends the signal `signal`; 0 only asks if the child is there. Windows: each signal but 0 ends it. An
    /// error if its status was taken: its id can belong to another process then.
    pub fn kill(&mut self, signal: i32) -> Result<()> {
        self.0.kill(signal)
    }

    /// The status of the child if it has ended. Never waits.
    pub fn try_end(&mut self) -> Result<Option<ExitStatus>> {
        self.0.try_end()
    }

    /// Waits for the end of the child.
    pub fn wait(&mut self) -> Result<ExitStatus> {
        self.0.wait()
    }

    /// For another thread that waits for the end.
    pub fn watch(&self) -> Result<Watch> {
        self.0.watch().map(Watch)
    }
}

/// Waits for the end of one child on another thread.
#[derive(Debug)]
pub struct Watch(sys::Watch);

impl Watch {
    /// Returns when the child has ended, not when a signal only stops it. Its status stays in the system
    /// for [`Child::try_end`].
    pub fn wait(self) -> Result<()> {
        sys::wait(self.0)
    }
}

/// What a process has to do once before its first child. Only the first call does it.
///
/// - Unix: SIGCHLD gets its default action. A process can start with this signal ignored (its parent did
///   so), and then the system throws the status of each child away. node sets all signals at its start.
/// - What the parent of this process left open for it does not go into a child: a descriptor above 2, and
///   on Windows also the 3 standard handles (a child gets those that its `Stdio` names in a copy). A child
///   that lives longer would hold the pipes of that parent open, which then waits for their end (libuv:
///   `uv_disable_stdio_inheritance`, which node calls at its start).
pub fn prepare() {
    static DONE: Once = Once::new();
    DONE.call_once(sys::prepare);
}
