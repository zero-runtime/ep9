//! The open files of a runtime by their number (`fs.openSync`, `fs.readSync`, `fs.writeSync`,
//! `fs.closeSync`, `fs.fstatSync`). Rust data only (rule G-1): `state.rs` `Shared` holds it, and its
//! drop closes what a program left open.
//!
//! ```text
//!  fd 0 to 2     a copy of the stream of the process, made at the first use. A write to 1 or 2 goes
//!                behind the text that `console.log` left in std's buffer, straight to the system: its
//!                error is the error of the call (EPIPE). A captured output gets the bytes instead
//!  other fds     a `File` that `open` made. unix: the number of the system. Windows: the smallest
//!                free number from 3 on, as the C runtime of node
//!  a number that is not here: EBADF (also one that the parent process left open: a gap)
//! ```
//!
//! `closeSync` of 0 to 2: the number is EBADF from then on, but the stream of the process stays open
//! (a gap: node closes it, and `console.log` writes nowhere).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read as _, Result, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::PoisonError;

use crate::state::Out;

/// The open files. `None`: a stream of the process that the program closed.
#[derive(Default)]
pub(crate) struct Files(RefCell<BTreeMap<i32, Option<Rc<File>>>>);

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
        files.insert(fd, Some(Rc::new(file)));
        fd
    }

    /// Closes `fd`.
    pub(super) fn close(&self, fd: i32) -> Result<()> {
        if (0..3).contains(&fd) {
            self.get(fd)?;
            // (the borrow ends before the drop of the file)
            let old = self.0.borrow_mut().insert(fd, None);
            drop(old);
            return Ok(());
        }
        let old = self.0.borrow_mut().remove(&fd);
        old.map(drop).ok_or_else(no_file)
    }

    /// The file `fd`.
    pub(super) fn get(&self, fd: i32) -> Result<Rc<File>> {
        let known = self.0.borrow().get(&fd).cloned();
        match known {
            Some(file) => file.ok_or_else(no_file),
            None if (0..3).contains(&fd) => {
                let file = Rc::new(std_file(fd)?);
                self.0.borrow_mut().insert(fd, Some(Rc::clone(&file)));
                Ok(file)
            }
            None => Err(no_file()),
        }
    }

    /// Reads into `buf` at `at`, or at the place of the file; the count of bytes (0: the end).
    pub(super) fn read(&self, fd: i32, buf: &mut [u8], at: Option<u64>) -> Result<usize> {
        let file = self.get(fd)?;
        read_result(again(|| match at {
            Some(at) => read_at(&file, buf, at),
            None if is_console(fd) => std::io::stdin().lock().read(buf),
            None => (&*file).read(buf),
        }))
    }

    /// Reads `fd` to its end.
    pub(super) fn read_all(&self, fd: i32) -> Result<Vec<u8>> {
        let file = self.get(fd)?;
        if is_console(fd) {
            let mut out: Vec<u8> = Vec::new();
            return read_result(std::io::stdin().lock().read_to_end(&mut out)).map(|_| out);
        }
        // (Windows: a pipe says that it is a file, with the bytes that wait in it now as its size)
        let size = if cfg!(windows) && (0..3).contains(&fd) {
            0
        } else {
            size_of(&file)
        };
        read_rest(&file, size)
    }

    /// Writes `bytes` (one write of the system) at `at`, or at the place of the file; the count of
    /// bytes. `out`: where the numbers 1 and 2 go.
    pub(super) fn write(&self, out: &Out, fd: i32, bytes: &[u8], at: Option<u64>) -> Result<usize> {
        let file = self.get(fd)?;
        if matches!(fd, 1 | 2) {
            match out.captured() {
                Ok(None) => {}
                Ok(Some(buf)) => {
                    let mut buf = buf.lock().unwrap_or_else(PoisonError::into_inner);
                    buf.extend_from_slice(bytes);
                    return Ok(bytes.len());
                }
                // (the text of `console.log` that waited could not go out)
                Err(e) if fd == 1 => return Err(e),
                Err(_) => {}
            }
            if is_console(fd) {
                let r = match fd {
                    1 => std::io::stdout().write(bytes).and_then(|n| {
                        std::io::stdout().flush()?;
                        Ok(n)
                    }),
                    _ => std::io::stderr().write(bytes),
                };
                return r.map_err(write_error);
            }
        }
        let r = again(|| match at {
            Some(at) => write_at(&file, bytes, at),
            None => (&*file).write(bytes),
        });
        r.map_err(write_error)
    }
}

/// `f` again while a signal stops it (libuv does so for a write).
fn again(mut f: impl FnMut() -> Result<usize>) -> Result<usize> {
    loop {
        match f() {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

/// True for a stream of the process that is a terminal of Windows: std gives the system the text in
/// the form that it wants (UTF-16).
fn is_console(fd: i32) -> bool {
    use std::io::IsTerminal as _;
    cfg!(windows)
        && match fd {
            0 => std::io::stdin().is_terminal(),
            1 => std::io::stdout().is_terminal(),
            2 => std::io::stderr().is_terminal(),
            _ => false,
        }
}

/// The size of a regular file; 0 for any other kind (the end of its reads says where it ends).
pub(super) fn size_of(file: &File) -> u64 {
    match file.metadata() {
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

/// Reads `file` from its place to its end. `size` is a guess of the count of bytes: with the right one
/// there is one read of the system, as in node.
pub(super) fn read_rest(mut file: &File, size: u64) -> Result<Vec<u8>> {
    let size = usize::try_from(size).unwrap_or(0);
    let mut out: Vec<u8> = Vec::new();
    if size > 0 {
        // (one byte more: a full buffer says that the file is longer than its size)
        out.resize(size + 1, 0);
        let n = read_result(again(|| file.read(&mut out)))?;
        out.truncate(n);
        if n == size {
            return Ok(out);
        }
    }
    read_result(file.read_to_end(&mut out)).map(|_| out)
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

/// As libuv: the place of the file is the old one after the call (a pipe has none).
#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> Result<usize> {
    let old = place_of(f);
    let r = std::os::windows::fs::FileExt::seek_read(f, buf, at);
    back_to(f, old);
    r
}

#[cfg(windows)]
fn place_of(mut f: &File) -> Option<u64> {
    std::io::Seek::stream_position(&mut f).ok()
}

#[cfg(windows)]
fn back_to(mut f: &File, place: Option<u64>) {
    if let Some(place) = place {
        let _ = std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(place));
    }
}

#[cfg(windows)]
fn write_at(f: &File, bytes: &[u8], at: u64) -> Result<usize> {
    let old = place_of(f);
    let r = std::os::windows::fs::FileExt::seek_write(f, bytes, at);
    back_to(f, old);
    r
}

/// The bits of node's open flags. A numeric flag of a program has the values of its system, and so
/// has the number that `lib/fs.js` makes of a text.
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
