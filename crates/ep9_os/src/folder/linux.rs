//! [`super::Folder`] on Linux: calls of the kernel, as in `files/linux.rs`.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{Error, Result};
use std::os::fd::FromRawFd as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use libc::{c_long, syscall};

use super::{Entry, Kind};
use crate::files::sys::{HERE, c_path, fd, sys};

/// An open folder.
#[derive(Debug)]
pub struct Folder(File);

/// The bytes of one read of a folder: about 1,000 names.
#[derive(Debug)]
pub struct Room(Vec<u8>);

impl Default for Room {
    fn default() -> Room {
        Room(vec![0; 32 * 1024])
    }
}

fn open_at(folder: c_long, name: &CStr) -> Result<Folder> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let none: c_long = 0;
    // SAFETY: `name` is a C string that lives until the call ends, and none of the numbers is a pointer.
    let new = sys(|| unsafe {
        syscall(
            libc::SYS_openat,
            folder,
            name.as_ptr(),
            c_long::from(flags),
            none,
        )
    })?;
    let new = i32::try_from(new).map_err(|_| Error::from_raw_os_error(libc::EBADF))?;
    // SAFETY: the call made this file number, and nothing else has it.
    Ok(Folder(unsafe { File::from_raw_fd(new) }))
}

/// (a name comes from the system, so it has no NUL)
fn c_name(name: &OsStr) -> Result<CString> {
    c_path(Path::new(name))
}

impl Folder {
    /// Opens the folder `path`; an error if it is a link.
    pub fn open(path: &Path) -> Result<Folder> {
        open_at(HERE, &c_path(path)?)
    }

    /// Opens the folder `name` in this one; an error if it is a link.
    pub fn folder(&self, name: &OsStr) -> Result<Folder> {
        open_at(fd(&self.0), &c_name(name)?)
    }

    /// The folder above.
    pub fn parent(&self) -> Result<Folder> {
        open_at(fd(&self.0), c"..")
    }

    /// Which folder is it? The numbers of the file system and of the folder in it.
    pub fn id(&self) -> Result<(u64, u64)> {
        let info = self.0.metadata()?;
        Ok((info.dev(), info.ino()))
    }

    /// Adds the next names in the folder to `out`; false at the end.
    pub fn read(&mut self, room: &mut Room, out: &mut Vec<Entry>) -> Result<bool> {
        let (at, len) = (room.0.as_mut_ptr(), room.0.len());
        // SAFETY: the kernel writes at most `len` bytes to `at`, the start of the bytes of `room`, which
        // nothing else uses until the call ends.
        let n = sys(|| unsafe { syscall(libc::SYS_getdents64, fd(&self.0), at, len) })?;
        entries(room.0.get(..n).unwrap_or_default(), out);
        Ok(n > 0)
    }

    /// Takes away the file or the link `name`.
    pub fn remove_file(&self, name: &OsStr) -> Result<()> {
        self.remove(name, 0)
    }

    /// Takes away the empty folder `name`.
    pub fn remove_folder(&self, name: &OsStr) -> Result<()> {
        self.remove(name, libc::AT_REMOVEDIR)
    }

    fn remove(&self, name: &OsStr, flags: i32) -> Result<()> {
        let name = c_name(name)?;
        // SAFETY: `name` is a C string that lives until the call ends, and none of the numbers is a
        // pointer.
        sys(|| unsafe {
            syscall(
                libc::SYS_unlinkat,
                fd(&self.0),
                name.as_ptr(),
                c_long::from(flags),
            )
        })
        .map(|_| ())
    }
}

/// Reads the rows of `getdents64`: the number of the file (8 bytes), a place (8), the length of the row
/// (2), the kind (1), the name and a 0. Without `.` and `..`. A row that does not fit ends the list.
fn entries(mut rest: &[u8], out: &mut Vec<Entry>) {
    while let Some((head, _)) = rest.split_first_chunk::<19>() {
        let [.., low, high, kind] = *head;
        let len = usize::from(u16::from_ne_bytes([low, high]));
        let Some((row, after)) = rest.split_at_checked(len.max(head.len())) else {
            return;
        };
        let name = row.get(head.len()..).unwrap_or_default();
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        if !matches!(name, b"." | b"..") {
            let kind = match kind {
                libc::DT_DIR => Kind::Folder,
                libc::DT_UNKNOWN => Kind::Unknown,
                _ => Kind::File,
            };
            out.push((OsString::from_vec(name.to_vec()), kind));
        }
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &[u8], kind: u8) -> Vec<u8> {
        let len = (19 + name.len() + 1).next_multiple_of(8);
        let mut row = vec![7; 16];
        row.extend(u16::try_from(len).unwrap_or(0).to_ne_bytes());
        row.push(kind);
        row.extend(name);
        row.resize(len, 0);
        row
    }

    #[test]
    fn the_rows_of_the_kernel() {
        let mut bytes = row(b".", libc::DT_DIR);
        bytes.extend(row(b"..", libc::DT_DIR));
        bytes.extend(row(b"a", libc::DT_REG));
        bytes.extend(row(b"\xff name", libc::DT_DIR));
        bytes.extend(row(b"...", libc::DT_LNK));
        bytes.extend(row(b"twelve bytes", libc::DT_UNKNOWN));
        let of = |bytes: &[u8]| {
            let mut out = Vec::new();
            entries(bytes, &mut out);
            out
        };
        let name = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
        let all = [
            (name(b"a"), Kind::File),
            (name(b"\xff name"), Kind::Folder),
            (name(b"..."), Kind::File),
            (name(b"twelve bytes"), Kind::Unknown),
        ];
        assert_eq!(of(&bytes), all);
        // (every cut of the bytes: no panic, and only whole rows)
        for end in 0..bytes.len() {
            assert!(all.starts_with(&of(&bytes[..end])));
        }
        assert!(of(&[0; 64]).iter().all(|(name, _)| name.is_empty()));
    }
}
