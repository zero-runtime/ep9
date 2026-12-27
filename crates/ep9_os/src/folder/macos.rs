//! [`super::Folder`] on macOS.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::{Error, Result};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd as _, FromRawFd as _, IntoRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStringExt as _;
use std::path::Path;
use std::ptr::NonNull;

use libc::c_int;

use super::{Entry, Kind};
use crate::files::sys::{c_path, check};

/// An open folder: the stream of its names, which owns the file number.
#[derive(Debug)]
pub struct Folder(NonNull<libc::DIR>);

/// (the C library has the room)
#[derive(Debug, Default)]
pub struct Room(());

/// The most names of one [`Folder::read`].
const NAMES: usize = 1000;

impl Drop for Folder {
    fn drop(&mut self) {
        // SAFETY: `open_at` made the stream, and nothing uses it after this.
        unsafe { libc::closedir(self.0.as_ptr()) };
    }
}

fn open_at(folder: c_int, name: &CStr) -> Result<Folder> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: `name` is a C string that lives until the call ends.
    let new = unsafe { libc::openat(folder, name.as_ptr(), flags) };
    check(new)?;
    // SAFETY: the call made this file number, and nothing else has it.
    let new = unsafe { OwnedFd::from_raw_fd(new) };
    // SAFETY: the number is that of an open folder.
    let stream = unsafe { libc::fdopendir(new.as_raw_fd()) };
    let stream = NonNull::new(stream).ok_or_else(Error::last_os_error)?;
    // (the stream closes the number from now on)
    let _ = new.into_raw_fd();
    Ok(Folder(stream))
}

/// (a name comes from the system, so it has no NUL)
fn c_name(name: &OsStr) -> Result<CString> {
    c_path(Path::new(name))
}

impl Folder {
    /// Opens the folder `path`; an error if it is a link.
    pub fn open(path: &Path) -> Result<Folder> {
        open_at(libc::AT_FDCWD, &c_path(path)?)
    }

    fn fd(&self) -> c_int {
        // SAFETY: the stream is open as long as `self` lives.
        unsafe { libc::dirfd(self.0.as_ptr()) }
    }

    /// Opens the folder `name` in this one; an error if it is a link.
    pub fn folder(&self, name: &OsStr) -> Result<Folder> {
        open_at(self.fd(), &c_name(name)?)
    }

    /// The folder above.
    pub fn parent(&self) -> Result<Folder> {
        open_at(self.fd(), c"..")
    }

    /// Which folder is it? The numbers of the file system and of the folder in it.
    pub fn id(&self) -> Result<(u64, u64)> {
        let mut out = MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: the file number is open, and `out` has the size and the alignment of the struct that
        // the call writes.
        check(unsafe { libc::fstat(self.fd(), out.as_mut_ptr()) })?;
        // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
        let info = unsafe { out.assume_init() };
        Ok((u64::from(info.st_dev.cast_unsigned()), info.st_ino))
    }

    /// Adds the next names in the folder to `out`; false at the end.
    pub fn read(&mut self, _room: &mut Room, out: &mut Vec<Entry>) -> Result<bool> {
        for _ in 0..NAMES {
            // SAFETY: the place of errno is valid for the life of the thread.
            unsafe { *libc::__error() = 0 };
            // SAFETY: the stream is open, and `&mut self` keeps every other use of it out.
            let row = unsafe { libc::readdir(self.0.as_ptr()) };
            if row.is_null() {
                let e = Error::last_os_error();
                return if e.raw_os_error() == Some(0) {
                    Ok(false)
                } else {
                    Err(e)
                };
            }
            // SAFETY: a row that is not null has a kind and a name that ends with a 0, and it stays until
            // the next call on the stream.
            let (kind, name) = unsafe {
                (
                    (*row).d_type,
                    CStr::from_ptr((&raw const (*row).d_name).cast()),
                )
            };
            let name = name.to_bytes();
            if matches!(name, b"." | b"..") {
                continue;
            }
            let kind = match kind {
                libc::DT_DIR => Kind::Folder,
                libc::DT_UNKNOWN => Kind::Unknown,
                _ => Kind::File,
            };
            out.push((OsString::from_vec(name.to_vec()), kind));
        }
        Ok(true)
    }

    /// Takes away the file or the link `name`.
    pub fn remove_file(&self, name: &OsStr) -> Result<()> {
        self.remove(name, 0)
    }

    /// Takes away the empty folder `name`.
    pub fn remove_folder(&self, name: &OsStr) -> Result<()> {
        self.remove(name, libc::AT_REMOVEDIR)
    }

    fn remove(&self, name: &OsStr, flags: c_int) -> Result<()> {
        let name = c_name(name)?;
        // SAFETY: the file number is open, and `name` is a C string that lives until the call ends.
        check(unsafe { libc::unlinkat(self.fd(), name.as_ptr(), flags) })
    }
}
