//! [`super`] on Linux and macOS.

use std::ffi::CString;
use std::fs::File;
use std::io::{Error, Result};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use super::SystemStats;

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from_raw_os_error(libc::EINVAL))
}

fn check(result: libc::c_int) -> Result<()> {
    if result == -1 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub(super) fn access(path: &Path, mode: i32) -> Result<()> {
    let path = c_path(path)?;
    // SAFETY: `path` is a C string that lives until the call ends.
    check(unsafe { libc::access(path.as_ptr(), mode) })
}

#[cfg(target_os = "linux")]
pub(super) fn clone_file(from: &File, to: &File) -> Result<()> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: both numbers are of files that are open during the call; FICLONE takes a number and no
    // pointer.
    check(unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE as _, from.as_raw_fd()) })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn clone_file(_from: &File, _to: &File) -> Result<()> {
    Err(Error::from_raw_os_error(libc::ENOSYS))
}

pub(super) fn system_stats(path: &Path) -> Result<SystemStats> {
    let path = c_path(path)?;
    let mut out = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is a C string that lives until the call ends, and `out` has the size and the
    // alignment of the struct that the call writes.
    check(unsafe { libc::statfs(path.as_ptr(), out.as_mut_ptr()) })?;
    // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
    let s = unsafe { out.assume_init() };
    #[cfg(target_os = "linux")]
    let fragment_size = s.f_frsize as u64;
    #[cfg(not(target_os = "linux"))]
    let fragment_size = u64::from(s.f_bsize);
    // (the types of the fields differ from system to system)
    #[allow(clippy::unnecessary_cast)]
    Ok(SystemStats {
        kind: s.f_type as u64,
        block_size: s.f_bsize as u64,
        fragment_size,
        blocks: s.f_blocks as u64,
        free: s.f_bfree as u64,
        available: s.f_bavail as u64,
        files: s.f_files as u64,
        free_files: s.f_ffree as u64,
    })
}
