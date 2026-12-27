//! What std does not have, on macOS.

use std::ffi::CString;
use std::fs::File;
use std::io::{Error, Result};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use super::SystemStats;

pub(crate) fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from_raw_os_error(libc::EINVAL))
}

pub(crate) fn check(result: libc::c_int) -> Result<()> {
    if result == -1 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub fn access(path: &Path, mode: i32) -> Result<()> {
    let path = c_path(path)?;
    // SAFETY: `path` is a C string that lives until the call ends.
    check(unsafe { libc::access(path.as_ptr(), mode) })
}

pub(super) fn clone_file(_from: &File, _to: &File) -> Result<()> {
    Err(Error::from_raw_os_error(libc::ENOSYS))
}

/// Makes the new file `to` with the blocks, the rights, the times and the attributes of `from`; the blocks
/// stay shared until one of the files changes. An error if `to` is there, or on another file system.
pub fn clone_to(from: &File, to: &Path) -> Result<()> {
    let to = c_path(to)?;
    // SAFETY: the file is open during the call, and `to` is a C string that lives until it ends.
    check(unsafe { libc::fclonefileat(from.as_raw_fd(), libc::AT_FDCWD, to.as_ptr(), 0) })
}

/// The bytes of the file go to the disk, and out of the memory of the disk, if the file has one: a device and
/// a folder of another computer know only `fsync` (libuv does the same).
pub(super) fn sync(file: &File) -> Result<()> {
    if file.sync_all().is_ok() {
        return Ok(());
    }
    // SAFETY: the file is open during the call.
    check(unsafe { libc::fsync(file.as_raw_fd()) })
}

/// Is there something to read, or the end (`write`: is there room for some bytes)? No wait.
pub(super) fn ready(file: &File, write: bool) -> bool {
    let mut ask = libc::pollfd {
        fd: file.as_raw_fd(),
        events: if write { libc::POLLOUT } else { libc::POLLIN },
        revents: 0,
    };
    // SAFETY: one struct at `ask`, which the call reads and writes and which lives until it ends.
    let r = unsafe { libc::poll(&raw mut ask, 1, 0) };
    // (an error: the call on the file says what it is)
    r != 0
}

pub(super) fn system_stats(path: &Path) -> Result<SystemStats> {
    let path = c_path(path)?;
    let mut out = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is a C string that lives until the call ends, and `out` has the size and the
    // alignment of the struct that the call writes.
    check(unsafe { libc::statfs(path.as_ptr(), out.as_mut_ptr()) })?;
    // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
    let s = unsafe { out.assume_init() };
    Ok(SystemStats {
        kind: s.f_type.into(),
        block_size: s.f_bsize.into(),
        fragment_size: s.f_bsize.into(),
        blocks: s.f_blocks,
        free: s.f_bfree,
        available: s.f_bavail,
        files: s.f_files,
        free_files: s.f_ffree,
    })
}
