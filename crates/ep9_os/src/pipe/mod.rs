//! The ends of the pipes of a child process that this process has: reads and writes on a thread that
//! another thread can end, and a write that never waits.
//!
//! ```text
//!  PipeReader::read(buf, bell)  waits for bytes, for the end, or for the bell (None)
//!  PipeWriter::start(bytes)     writes what the pipe takes now: the thread of the loop calls it, so these
//!                               bytes are on their way also if the program ends right after it
//!  PipeWriter::finish(bell)     waits until the rest is out, or for the bell (None)
//!  PipeProbe::ends              from any thread: does a finish that waits come back now?
//!  Bell::ring                   from any thread, once and for all. After it each read and each finish
//!                               comes back every 50 ms with None, so its thread asks if its own pipe is
//!                               closed (all pipes of a child have one bell)
//!
//!  unix     poll of the pipe and of the bell (an eventfd, or a pipe on macOS); the write end does not block
//!  Windows  overlapped reads and writes with an event for each end; the bell is an event too
//! ```
//!
//! With no bell a thread stays in its read until the child writes or ends. A child that lives on (it has
//! left the pipe to a process of its own) would keep a descriptor and a thread for each closed stream.

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

use std::io::Result;

#[cfg(windows)]
pub(crate) use sys::event;

/// The own end of a pipe, as the system gives it.
#[cfg(unix)]
pub type End = std::os::fd::OwnedFd;
/// The own end of a pipe, as the system gives it: one of `std::process`, which takes overlapped calls.
#[cfg(windows)]
pub type End = std::os::windows::io::OwnedHandle;

/// Ends the waits of the [`PipeReader`]s and [`PipeWriter`]s that got it.
#[derive(Debug)]
pub struct Bell(sys::Bell);

impl Bell {
    pub fn new() -> Result<Bell> {
        sys::Bell::new().map(Bell)
    }

    pub fn ring(&self) {
        self.0.ring();
    }

    #[cfg(windows)]
    pub(crate) fn raw(&self) -> *mut std::ffi::c_void {
        self.0.raw()
    }
}

/// How long a wait takes at most once the bell has rung.
const AFTER_THE_BELL: u32 = 50;

/// The end of an output pipe of a child.
#[derive(Debug)]
pub struct PipeReader(sys::Reader);

impl PipeReader {
    pub fn new(end: End) -> Result<PipeReader> {
        sys::Reader::new(end).map(PipeReader)
    }

    /// For a thread that does not have this end.
    #[cfg(windows)]
    pub fn probe(&self) -> ReadProbe {
        ReadProbe(self.0.probe())
    }

    /// Reads what is there into `buf`, which is not empty, and waits if nothing is there: the count of
    /// bytes, 0 at the end of the pipe. `None`: the bell. No byte is lost then.
    pub fn read(&mut self, buf: &mut [u8], bell: &Bell) -> Result<Option<usize>> {
        self.0.read(buf, &bell.0)
    }
}

/// The end of the stdin of a child. A drop closes it; what [`PipeWriter::finish`] has not written is lost.
#[derive(Debug)]
pub struct PipeWriter(sys::Writer);

impl PipeWriter {
    pub fn new(end: End) -> Result<PipeWriter> {
        sys::Writer::new(end).map(PipeWriter)
    }

    /// For a thread that does not have this end.
    pub fn probe(&self) -> PipeProbe {
        PipeProbe(self.0.probe())
    }

    /// Writes `bytes` as far as the pipe takes them now (unix: 64 KB at most), with no wait for the reader.
    /// False: there is a rest for [`PipeWriter::finish`], which has to come before the next start.
    pub fn start(&mut self, bytes: Vec<u8>) -> Result<bool> {
        self.0.start(bytes)
    }

    /// Waits until the reader has taken enough and the rest of [`PipeWriter::start`] is out. `None`: the bell;
    /// the rest is still there.
    pub fn finish(&mut self, bell: &Bell) -> Result<Option<()>> {
        self.0.finish(&bell.0)
    }
}

/// Asks about a [`PipeReader`] that another thread has. It does not keep the pipe open.
#[cfg(windows)]
#[derive(Debug)]
pub struct ReadProbe(sys::ReadProbe);

#[cfg(windows)]
impl ReadProbe {
    /// The pipe has bytes to read or its other end is closed (`PeekNamedPipe`, no wait). False once the
    /// reader has been dropped.
    pub fn has_ready(&self) -> bool {
        self.0.has_ready()
    }
}

/// Asks about a [`PipeWriter`] that another thread has. It does not keep the pipe open.
#[derive(Debug)]
pub struct PipeProbe(sys::Probe);

impl PipeProbe {
    /// A [`PipeWriter::finish`] that waits comes back now: nobody has the other end any more. (Windows: its
    /// call has ended.) False for a closed pipe.
    pub fn ends(&self) -> bool {
        self.0.ends()
    }
}

#[cfg(test)]
mod tests;
