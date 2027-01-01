//! inotify.

use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result};
use std::os::fd::{AsRawFd, FromRawFd as _, RawFd};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::Path;

use super::Kind;

/// What libuv asks for.
const EVENTS: u32 = libc::IN_ATTRIB
    | libc::IN_CREATE
    | libc::IN_MODIFY
    | libc::IN_DELETE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO;

/// The size of `struct inotify_event` with no name.
const HEAD: usize = 16;

/// The watches of one loop.
#[derive(Debug)]
pub struct Queue(File);

/// An event as the kernel gives it.
#[derive(Debug)]
pub struct Raw<'a> {
    /// What [`Queue::add`] gave.
    pub watch: i32,
    pub kind: Kind,
    /// The file in the folder. `None`: the watched path itself.
    pub name: Option<&'a OsStr>,
    /// The kernel has ended the watch: the path is gone.
    pub ended: bool,
}

impl Queue {
    pub fn new() -> Result<Queue> {
        // SAFETY: the call reads no memory.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd == -1 {
            return Err(Error::last_os_error());
        }
        // SAFETY: the call gave this number to nobody else.
        Ok(Queue(unsafe { File::from_raw_fd(fd) }))
    }

    /// Watches `path`. A path that is the same file as an older one has its number.
    pub fn add(&self, path: &Path) -> Result<i32> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: the descriptor is open, and `path` ends with a NUL and lives for the call.
        let watch = unsafe { libc::inotify_add_watch(self.0.as_raw_fd(), path.as_ptr(), EVENTS) };
        match watch {
            -1 => Err(Error::last_os_error()),
            n => Ok(n),
        }
    }

    /// Ends the watch `watch`. (An error: the kernel has ended it.)
    pub fn remove(&self, watch: i32) {
        // SAFETY: the descriptor is open; the call reads no memory.
        unsafe { libc::inotify_rm_watch(self.0.as_raw_fd(), watch) };
    }

    /// Reads events into `buf` (4 KiB at least): how many bytes. `WouldBlock`: there are none.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        loop {
            match (&self.0).read(buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }

    /// The first event of `bytes` ([`Queue::read`]), and its size.
    pub fn first(bytes: &[u8]) -> Option<(Raw<'_>, usize)> {
        let word = |at: usize| -> Option<[u8; 4]> { bytes.get(at..at + 4)?.try_into().ok() };
        let watch = i32::from_ne_bytes(word(0)?);
        let mask = u32::from_ne_bytes(word(4)?);
        let len = u32::from_ne_bytes(word(12)?) as usize;
        let name = bytes.get(HEAD..HEAD + len)?;
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        // (libuv: a rename wins if both are there)
        let kind = match mask & !(libc::IN_ATTRIB | libc::IN_MODIFY) {
            0 => Kind::Change,
            _ => Kind::Rename,
        };
        let raw = Raw {
            watch,
            kind,
            name: (len > 0).then(|| OsStr::from_bytes(name)),
            ended: mask & libc::IN_IGNORED != 0,
        };
        Some((raw, HEAD + len))
    }
}

impl AsRawFd for Queue {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// The part of `path` behind its last slash (`uv__basename_r`).
pub fn name_of(path: &Path) -> OsString {
    let path = path.as_os_str().as_bytes();
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
    OsString::from_vec(name.to_vec())
}
