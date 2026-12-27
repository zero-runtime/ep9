//! [`super`] on Linux: each function is one call of the kernel.
//!
//! ```text
//!  std::fs::rename(..)  needs the name `rename` of the C library: the loader of the system looks it up at
//!                       every start of ep9 (about 600 instructions), also for a program that never calls it
//!  sys(SYS_renameat2)   needs only the name `syscall`, which std needs anyway
//! ```
//!
//! The kernel takes the same structs as the C library here (both Linux systems have 64 bits), and the calls
//! are those that glibc makes for the function of the same name.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use libc::{c_long, syscall, timespec};

use super::{SystemStats, Times};

pub(crate) fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from_raw_os_error(libc::EINVAL))
}

/// Makes a call until no signal stops it; its number.
pub(crate) fn sys(mut call: impl FnMut() -> c_long) -> Result<usize> {
    loop {
        match usize::try_from(call()) {
            Ok(n) => return Ok(n),
            Err(_) => {
                let e = Error::last_os_error();
                if e.kind() != ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
}

pub(crate) const HERE: c_long = libc::AT_FDCWD as c_long;

pub(crate) fn fd(file: &File) -> c_long {
    c_long::from(file.as_raw_fd())
}

/// A call that takes a folder number, a path, and numbers.
fn at_path(number: c_long, path: &Path, a: c_long, b: c_long, c: c_long) -> Result<()> {
    let path: &CStr = &c_path(path)?;
    // SAFETY: `path` is a C string that lives until the call ends, and none of the numbers is a pointer.
    sys(|| unsafe { syscall(number, HERE, path.as_ptr(), a, b, c) }).map(|_| ())
}

/// A call that takes the number of an open file, and numbers.
fn on_file(number: c_long, file: &File, a: c_long, b: c_long) -> Result<()> {
    // SAFETY: the file is open during the call, and none of the numbers is a pointer.
    sys(|| unsafe { syscall(number, fd(file), a, b) }).map(|_| ())
}

pub fn access(path: &Path, mode: i32) -> Result<()> {
    at_path(libc::SYS_faccessat, path, mode.into(), 0, 0)
}

pub fn chmod(path: &Path, mode: u32) -> Result<()> {
    at_path(libc::SYS_fchmodat, path, mode.into(), 0, 0)
}

pub fn fchmod(file: &File, mode: u32) -> Result<()> {
    on_file(libc::SYS_fchmod, file, mode.into(), 0)
}

/// (-1: no change)
fn owner(id: Option<u32>) -> c_long {
    c_long::from(id.unwrap_or(u32::MAX))
}

pub fn chown(path: &Path, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    at_path(libc::SYS_fchownat, path, owner(uid), owner(gid), 0)
}

pub fn lchown(path: &Path, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    let flags = libc::AT_SYMLINK_NOFOLLOW.into();
    at_path(libc::SYS_fchownat, path, owner(uid), owner(gid), flags)
}

pub fn fchown(file: &File, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    on_file(libc::SYS_fchown, file, owner(uid), owner(gid))
}

pub fn sync_data(file: &File) -> Result<()> {
    on_file(libc::SYS_fdatasync, file, 0, 0)
}

pub fn set_len(file: &File, size: u64) -> Result<()> {
    let size = c_long::try_from(size).map_err(|_| Error::from(ErrorKind::InvalidInput))?;
    on_file(libc::SYS_ftruncate, file, size, 0)
}

pub fn remove_dir(path: &Path) -> Result<()> {
    at_path(libc::SYS_unlinkat, path, libc::AT_REMOVEDIR.into(), 0, 0)
}

pub fn rename(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are C strings that live until the call ends.
    sys(|| unsafe {
        syscall(
            libc::SYS_renameat2,
            HERE,
            from.as_ptr(),
            HERE,
            to.as_ptr(),
            0 as c_long,
        )
    })
    .map(|_| ())
}

/// Another name of a file; of a link itself, if `from` is one.
pub fn hard_link(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both are C strings that live until the call ends.
    sys(|| unsafe {
        syscall(
            libc::SYS_linkat,
            HERE,
            from.as_ptr(),
            HERE,
            to.as_ptr(),
            0 as c_long,
        )
    })
    .map(|_| ())
}

pub fn symlink(target: &Path, link: &Path) -> Result<()> {
    let (target, link) = (c_path(target)?, c_path(link)?);
    // SAFETY: both are C strings that live until the call ends.
    sys(|| unsafe { syscall(libc::SYS_symlinkat, target.as_ptr(), HERE, link.as_ptr()) })
        .map(|_| ())
}

// ---- times ---------------------------------------------------------------------------------------

fn timespec_of(time: Option<SystemTime>) -> Result<timespec> {
    let mut out = MaybeUninit::<timespec>::zeroed();
    // SAFETY: zeros are a value of each field.
    let out = unsafe { out.assume_init_mut() };
    let Some(time) = time else {
        out.tv_nsec = libc::UTIME_OMIT;
        return Ok(*out);
    };
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos().cast_signed(),
        Err(before) => -before.duration().as_nanos().cast_signed(),
    };
    let too_far = |_| Error::from(ErrorKind::InvalidInput);
    out.tv_sec = nanos
        .div_euclid(1_000_000_000)
        .try_into()
        .map_err(too_far)?;
    out.tv_nsec = nanos
        .rem_euclid(1_000_000_000)
        .try_into()
        .map_err(too_far)?;
    Ok(*out)
}

fn timespecs(times: &Times) -> Result<[timespec; 2]> {
    Ok([timespec_of(times.accessed)?, timespec_of(times.modified)?])
}

pub fn set_times(path: &Path, times: &Times, follow: bool) -> Result<()> {
    let (path, times) = (c_path(path)?, timespecs(times)?);
    let flags = if follow { 0 } else { libc::AT_SYMLINK_NOFOLLOW };
    // SAFETY: `path` is a C string, `times` are the 2 structs that the call reads; both live until it ends.
    sys(|| unsafe {
        syscall(
            libc::SYS_utimensat,
            HERE,
            path.as_ptr(),
            times.as_ptr(),
            c_long::from(flags),
        )
    })
    .map(|_| ())
}

pub fn set_file_times(file: &File, times: &Times) -> Result<()> {
    let times = timespecs(times)?;
    // SAFETY: the file is open during the call, no path means the file itself, and `times` are the 2
    // structs that the call reads; they live until it ends.
    sys(|| unsafe {
        syscall(
            libc::SYS_utimensat,
            fd(file),
            std::ptr::null::<libc::c_char>(),
            times.as_ptr(),
            0 as c_long,
        )
    })
    .map(|_| ())
}

// ---- bytes ---------------------------------------------------------------------------------------

pub(super) fn clone_file(from: &File, to: &File) -> Result<()> {
    // (FICLONE takes the number of the other file and no pointer)
    on_file(libc::SYS_ioctl, to, libc::FICLONE as c_long, fd(from))
}

/// The most bytes of one step (the kernel takes at most 2 GiB less a page).
const STEP: usize = 1 << 30;

/// The kernel copies: shared blocks where the file system has them.
fn copy_range(from: &File, to: &File, count: usize) -> Result<usize> {
    let none = std::ptr::null_mut::<libc::off_t>();
    // SAFETY: both files are open during the call; with no pointer to a place it takes the places of the
    // files and moves them.
    sys(|| unsafe {
        syscall(
            libc::SYS_copy_file_range,
            fd(from),
            none,
            fd(to),
            none,
            count,
            0 as c_long,
        )
    })
}

/// The kernel copies from the pages of `from`: between two file systems.
fn send(from: &File, to: &File, count: usize) -> Result<usize> {
    let none = std::ptr::null_mut::<libc::off_t>();
    // SAFETY: (see `copy_range`)
    sys(|| unsafe { syscall(libc::SYS_sendfile, fd(to), fd(from), none, count) })
}

/// A copy that goes on: how its next bytes go.
///
/// Each way goes on where the one before it ended. A way that gives nothing says nothing: files of /proc
/// and pipes look empty to the kernel's ways, so the last one is a read until it gives nothing.
#[derive(Debug, Default)]
pub struct Copying {
    /// How many ways gave nothing: 0 `copy_file_range`, 1 `sendfile`, 2 reads and writes.
    given_up: u8,
    buf: Vec<u8>,
}

impl Copying {
    /// Copies the next bytes of `from` to `to`, at most `most`; their count, 0 at the end.
    pub fn next(&mut self, from: &File, to: &File, most: u64) -> Result<u64> {
        let count = usize::try_from(most).unwrap_or(STEP).min(STEP);
        while self.given_up < 2 && count > 0 {
            let way = if self.given_up == 0 { copy_range } else { send };
            match way(from, to, count) {
                Ok(0) | Err(_) => self.given_up += 1,
                Ok(n) => return Ok(n as u64),
            }
        }
        super::read_and_write(from, to, count, &mut self.buf)
    }
}

/// Is the file a terminal? (`isatty`: only a terminal has these numbers.)
pub(super) fn is_terminal(file: &File) -> bool {
    // (more room than the `termios` of the kernel on each system: 36 to 44 bytes)
    let mut numbers = [0_u32; 32];
    let fd = file.as_raw_fd() as c_long;
    // SAFETY: the kernel writes at most the size of its `termios` at `numbers`, which is larger, has the
    // alignment of its fields and lives until the call ends.
    let r = sys(|| unsafe {
        syscall(
            libc::SYS_ioctl,
            fd,
            libc::TCGETS as c_long,
            numbers.as_mut_ptr(),
        )
    });
    r.is_ok()
}

/// Is there something to read, or the end (`write`: is there room for some bytes)? No wait.
pub(super) fn ready(file: &File, write: bool) -> bool {
    let mut ask = libc::pollfd {
        fd: file.as_raw_fd(),
        events: if write { libc::POLLOUT } else { libc::POLLIN },
        revents: 0,
    };
    let now = timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let none = std::ptr::null::<libc::sigset_t>();
    // SAFETY: one struct at `ask` that the call reads and writes, one time that it reads; both live until
    // it ends. No set of signals.
    let r = sys(|| unsafe {
        syscall(
            libc::SYS_ppoll,
            &raw mut ask,
            1 as c_long,
            &raw const now,
            none,
            0 as c_long,
        )
    });
    // (an error: the call on the file says what it is)
    !matches!(r, Ok(0))
}

pub(super) fn system_stats(path: &Path) -> Result<SystemStats> {
    let path = c_path(path)?;
    let mut out = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is a C string that lives until the call ends, and `out` has the size and the
    // alignment of the struct that the call writes.
    sys(|| unsafe { syscall(libc::SYS_statfs, path.as_ptr(), out.as_mut_ptr()) })?;
    // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
    let s = unsafe { out.assume_init() };
    // (the types of the fields differ from C library to C library)
    #[allow(clippy::unnecessary_cast)]
    Ok(SystemStats {
        kind: s.f_type as u64,
        block_size: s.f_bsize as u64,
        fragment_size: s.f_frsize as u64,
        blocks: s.f_blocks as u64,
        free: s.f_bfree as u64,
        available: s.f_bavail as u64,
        files: s.f_files as u64,
        free_files: s.f_ffree as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn times_for_the_system() {
        let of = |time| timespec_of(time).map(|t| (t.tv_sec, t.tv_nsec)).unwrap();
        assert_eq!(of(None), (0, libc::UTIME_OMIT));
        assert_eq!(of(Some(UNIX_EPOCH)), (0, 0));
        let millis = Duration::from_millis;
        assert_eq!(of(Some(UNIX_EPOCH + millis(1_500))), (1, 500_000_000));
        assert_eq!(of(Some(UNIX_EPOCH - millis(1_500))), (-2, 500_000_000));
        let times = Times {
            accessed: None,
            modified: Some(UNIX_EPOCH),
        };
        assert_eq!(timespecs(&times).unwrap()[1].tv_nsec, 0);
    }

    #[test]
    fn paths_for_the_system() {
        assert_eq!(c_path(Path::new("a b")).unwrap().as_bytes(), b"a b");
        assert!(c_path(Path::new("a\0b")).is_err());
    }
}
