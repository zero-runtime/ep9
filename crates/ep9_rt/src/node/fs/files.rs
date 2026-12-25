//! The open files of a runtime by their number (`fs.openSync`, `fs.readSync`, `fs.writeSync`,
//! `fs.closeSync`, `fs.fstatSync`). Rust data only (rule G-1): `state.rs` `Shared` holds it, and its
//! drop closes what a program left open.
//!
//! ```text
//!  fd 0          std's stdin
//!  fd 1, 2       the output of the runtime (`Out`: the order of all writes stays; a capture works)
//!  other fds     a `File` that `open` made. unix: the number of the system. Windows: the smallest
//!                free number from 3 on, as the C runtime of node
//!  a number that is not here: EBADF (also one that the parent process left open: a gap)
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{Error, Read as _, Result, Write as _};
use std::path::Path;
use std::rc::Rc;

/// The open files.
#[derive(Default)]
pub(crate) struct Files(RefCell<BTreeMap<i32, Rc<File>>>);

/// The error of a number with no file: EBADF (9 on unix; ERROR_INVALID_HANDLE on Windows).
fn no_file() -> Error {
    Error::from_raw_os_error(if cfg!(windows) { 6 } else { 9 })
}

impl Files {
    /// Keeps `file`; its number.
    pub(super) fn add(&self, file: File) -> i32 {
        let mut files = self.0.borrow_mut();
        #[cfg(unix)]
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        #[cfg(not(unix))]
        let fd = (3..).find(|n| !files.contains_key(n)).unwrap_or(i32::MAX);
        files.insert(fd, Rc::new(file));
        fd
    }

    /// Closes `fd`. The numbers 0 to 2 stay open (the runtime still writes there).
    pub(super) fn close(&self, fd: i32) -> Result<()> {
        if (0..3).contains(&fd) {
            return Ok(());
        }
        // (the borrow ends before the drop of the file)
        let old = self.0.borrow_mut().remove(&fd);
        old.map(drop).ok_or_else(no_file)
    }

    /// The file `fd`, or `None` for 0 to 2.
    pub(super) fn get(&self, fd: i32) -> Result<Option<Rc<File>>> {
        if (0..3).contains(&fd) {
            return Ok(None);
        }
        let file = self.0.borrow().get(&fd).map(Rc::clone);
        file.map(Some).ok_or_else(no_file)
    }

    /// The metadata of `fd`.
    pub(super) fn stat(&self, fd: i32) -> Result<Metadata> {
        match self.get(fd)? {
            Some(f) => f.metadata(),
            None => std_file(fd)?.metadata(),
        }
    }

    /// Reads into `buf` at `at`, or at the place of the file; the count of bytes (0: the end).
    pub(super) fn read(&self, fd: i32, buf: &mut [u8], at: Option<u64>) -> Result<usize> {
        let file = self.get(fd)?;
        loop {
            let r = match &file {
                Some(f) => match at {
                    Some(at) => read_at(f, buf, at),
                    None => (&**f).read(buf),
                },
                None if fd == 0 => std::io::stdin().lock().read(buf),
                None => std_file(fd)?.read(buf),
            };
            match r {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                r => return read_result(r),
            }
        }
    }

    /// Reads `fd` to its end.
    pub(super) fn read_all(&self, fd: i32) -> Result<Vec<u8>> {
        let mut out: Vec<u8> = Vec::new();
        let r = match self.get(fd)? {
            Some(f) => (&*f).read_to_end(&mut out),
            None if fd == 0 => std::io::stdin().lock().read_to_end(&mut out),
            None => std_file(fd)?.read_to_end(&mut out),
        };
        read_result(r).map(|_| out)
    }

    /// Writes `bytes` (one write of the system) at `at`, or at the place of the file; the count of
    /// bytes. `fd` is not 1 or 2.
    pub(super) fn write(&self, fd: i32, bytes: &[u8], at: Option<u64>) -> Result<usize> {
        let Some(file) = self.get(fd)? else {
            return Err(no_file());
        };
        let r = match at {
            Some(at) => write_at(&file, bytes, at),
            None => (&*file).write(bytes),
        };
        r.map_err(write_error)
    }
}

/// libuv on Windows: a handle with no right to write is EBADF (ERROR_INVALID_FLAGS), not EPERM.
pub(super) fn write_error(e: Error) -> Error {
    if cfg!(windows) && e.raw_os_error() == Some(5) {
        return Error::from_raw_os_error(1004);
    }
    e
}

/// The result of a read as libuv gives it: on Windows a handle with no right to read is EBADF, and
/// the end of a file or a closed pipe is 0 bytes.
pub(super) fn read_result(r: Result<usize>) -> Result<usize> {
    match r {
        Err(e) if cfg!(windows) => match e.raw_os_error() {
            Some(5) => Err(Error::from_raw_os_error(1004)),
            Some(38 | 109) => Ok(0),
            _ => Err(e),
        },
        r => r,
    }
}

/// A copy of the standard stream `fd` (0 to 2) as a `File`.
fn std_file(fd: i32) -> Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let owned = match fd {
            0 => std::io::stdin().as_fd().try_clone_to_owned(),
            1 => std::io::stdout().as_fd().try_clone_to_owned(),
            _ => std::io::stderr().as_fd().try_clone_to_owned(),
        };
        owned.map(File::from)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let owned = match fd {
            0 => std::io::stdin().as_handle().try_clone_to_owned(),
            1 => std::io::stdout().as_handle().try_clone_to_owned(),
            _ => std::io::stderr().as_handle().try_clone_to_owned(),
        };
        owned.map(File::from)
    }
}

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, at)
}

#[cfg(unix)]
fn write_at(f: &File, bytes: &[u8], at: u64) -> Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, bytes, at)
}

/// As libuv: the place of the file is the old one after the call.
#[cfg(windows)]
fn read_at(mut f: &File, buf: &mut [u8], at: u64) -> Result<usize> {
    use std::io::{Seek as _, SeekFrom};
    let old = f.stream_position()?;
    let r = std::os::windows::fs::FileExt::seek_read(f, buf, at);
    f.seek(SeekFrom::Start(old))?;
    r
}

#[cfg(windows)]
fn write_at(mut f: &File, bytes: &[u8], at: u64) -> Result<usize> {
    use std::io::{Seek as _, SeekFrom};
    let old = f.stream_position()?;
    let r = std::os::windows::fs::FileExt::seek_write(f, bytes, at);
    f.seek(SeekFrom::Start(old))?;
    r
}

/// The bits of node's open flags. A numeric flag of a program has the values of its system, and so
/// has the number that `lib/fs.js` makes of a text (`n.flags`).
pub(super) struct Flags {
    pub(super) wronly: i32,
    pub(super) rdwr: i32,
    pub(super) creat: i32,
    pub(super) excl: i32,
    pub(super) trunc: i32,
    pub(super) append: i32,
    pub(super) sync: i32,
}

pub(super) const FLAGS: Flags = if cfg!(target_os = "macos") {
    Flags {
        wronly: 1,
        rdwr: 2,
        creat: 0x200,
        excl: 0x800,
        trunc: 0x400,
        append: 8,
        sync: 0x80,
    }
} else if cfg!(windows) {
    Flags {
        wronly: 1,
        rdwr: 2,
        creat: 0x100,
        excl: 0x400,
        trunc: 0x200,
        append: 8,
        // (libuv has no O_SYNC here: node's constant is not there, so it counts as 0)
        sync: 0,
    }
} else {
    Flags {
        wronly: 1,
        rdwr: 2,
        creat: 0o100,
        excl: 0o200,
        trunc: 0o1000,
        append: 0o2000,
        sync: 0o4010000,
    }
};

/// Opens `path` as libuv does for the numeric `flags`; `mode` is the mode of a new file (on
/// Windows only: can it be written?).
pub(super) fn open(path: &Path, flags: i32, mode: u32) -> Result<File> {
    let (write_only, both) = (flags & 3 == FLAGS.wronly, flags & 3 == FLAGS.rdwr);
    let mut o = OpenOptions::new();
    o.read(!write_only).write(write_only || both);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // The system reads all bits but the access itself.
        o.custom_flags(flags & !3).mode(mode);
        o.open(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        let has = |bit: i32| flags & bit != 0;
        if has(FLAGS.append) {
            o.write(false).append(true);
        }
        if has(FLAGS.creat) && has(FLAGS.excl) {
            o.create_new(true);
        } else {
            o.create(has(FLAGS.creat)).truncate(has(FLAGS.trunc));
        }
        // A new file with a mode that lets nobody write gets FILE_ATTRIBUTE_READONLY.
        if has(FLAGS.creat) && mode & 0o200 == 0 {
            o.attributes(1);
        }
        // FILE_FLAG_BACKUP_SEMANTICS: a directory can be opened too (its read is EISDIR).
        o.custom_flags(0x0200_0000);
        o.open(path).map_err(|e| {
            // A directory, opened to write: ERROR_FILE_EXISTS, or ERROR_ACCESS_DENIED or
            // ERROR_INVALID_PARAMETER in the way that Rust makes a file empty. libuv: EISDIR.
            let code = matches!(e.raw_os_error(), Some(5 | 80 | 87));
            let dir = code && has(FLAGS.creat) && !has(FLAGS.excl);
            if dir && path.is_dir() {
                return Error::from_raw_os_error(1);
            }
            e
        })
    }
}
