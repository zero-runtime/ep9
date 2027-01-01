//! What changes in files and folders (`fs.watch`): the calls that libuv makes for `uv_fs_event_t`.
//!
//! ```text
//!  Linux    Queue     inotify: one descriptor for all paths. Queue::add(path) ─► the number of the watch;
//!                     Queue::read ─► Raw { watch, kind, name }                  (deps/uv/src/unix/linux.c)
//!  macOS    Queue     a kqueue with the open files: one event for each Queue::add  (.../unix/kqueue.c)
//!           Folders   FSEvents: one stream for all folders, on a queue of the system   (.../unix/fsevents.c)
//!  Windows  Folders   ReadDirectoryChangesW and a completion port with one thread    (.../win/fs-event.c)
//! ```
//!
//! A `Queue` (Linux and macOS) is a descriptor for a reactor: it has something to read when a path changed, and a read never
//! waits. `Folders` (macOS and Windows) calls a function on a thread of its own for each event. No function here knows JS.
//!
//! Copyright Joyent, Inc. and other libuv contributors for what is ported from libuv 1.52.1 (MIT:
//! `THIRD-PARTY-LICENSE`).

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

use std::ffi::OsString;

#[cfg(windows)]
pub use sys::Folders;
#[cfg(unix)]
pub use sys::Queue;
#[cfg(target_os = "macos")]
pub use sys::{File, Fired, Folders};
#[cfg(target_os = "linux")]
pub use sys::{Raw, name_of};

/// What happened (`UV_CHANGE`, `UV_RENAME`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The bytes or the attributes.
    Change,
    /// A name came, went or moved.
    Rename,
}

/// One event. `name`: the file in the folder, or the watched file itself; `None`: the system did not say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    pub name: Option<OsString>,
}

/// Gets the events of one folder, on another thread. After an error nothing more comes.
#[cfg(any(target_os = "macos", windows))]
pub type Tell = Box<dyn Fn(std::io::Result<Event>) + Send + Sync>;

#[cfg(test)]
mod tests;
