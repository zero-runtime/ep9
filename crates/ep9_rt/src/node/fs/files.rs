//! The open files of a runtime by their number (`fs.openSync`, `fs.readSync`, `fs.writeSync`,
//! `fs.closeSync`, `fs.fstatSync`). Rust data only (rule G-1): `state.rs` `Shared` holds it, and its
//! drop closes what a program left open.
//!
//! ```text
//!  fd 0 to 2     a copy of the stream of the process, made at the first use. A write to 1 or 2 goes
//!                behind the text that `console.log` left in std's buffer, straight to the system: its
//!                error is the error of the call (EPIPE). A captured output gets the bytes instead
//!  other fds     a `File` that `open` made. unix: the number of the system. Windows: the smallest
//!                free number from 3 on, as the C runtime of node ([`Numbers`]). All threads of a program
//!                take from one set
//!  a number that is not here: EBADF (also one that the parent process left open, or a file of
//!                another thread: gaps)
//!
//!  a whole file, sync     [`Whole`]: up to the size that it has at the open; utf8 text and a file with
//!                         no size: to the end
//!  a whole file, async    pieces of 512 KB (64 KB of a file with no size), one for each POLL phase.
//!                         A Buffer has its bytes from the start, and [`Files::read`] fills it; a text
//!                         in utf8 and a file with no size are gathered here ([`Pieces`])
//! ```
//!
//! `closeSync` of 0 to 2: the number is EBADF from then on, but the stream of the process stays open
//! (a gap: node closes it, and `console.log` writes nowhere).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
#[cfg(any(not(unix), test))]
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read as _, Result, Write as _};
use std::path::Path;
use std::sync::{Arc, PoisonError};
#[cfg(any(not(unix), test))]
use std::sync::{Mutex, MutexGuard};

use super::work::Works;
use crate::state::Out;

/// The open files.
pub(crate) struct Files {
    /// `None`: a stream of the process that the program closed. (A thread that makes a call on a file holds it too:
    /// a file that closes meanwhile closes after the call.)
    open: RefCell<BTreeMap<i32, Option<Arc<File>>>>,
    numbers: SharedNumbers,
    /// The async calls that do not end in one step.
    pub(super) works: Works,
    /// How many times each number was closed.
    closes: RefCell<BTreeMap<i32, u32>>,
    /// (see [`Files::room`])
    room: Cell<Vec<u8>>,
    /// Reusable read scratch buffer up to 64 KiB (`fs/streams.rs`).
    read_buf: Cell<Vec<u8>>,
}

impl Files {
    /// The files stay open behind the end of this runtime (a worker with `trackUnmanagedFds: false`).
    pub(crate) fn leave_open(&self) {
        std::mem::forget(self.open.take());
    }
}

/// The most bytes that [`Files::keep_room`] keeps.
const MOST_ROOM: usize = 16 * 1024;

/// The `Numbers` of a program: its runtimes, one on each thread, share them. So a number of one thread
/// never names a file of another one there, as on unix, where the system gives the numbers.
#[derive(Clone, Default)]
pub(crate) struct SharedNumbers(#[cfg(any(not(unix), test))] Arc<Mutex<Numbers>>);

#[cfg(any(not(unix), test))]
impl SharedNumbers {
    fn lock(&self) -> MutexGuard<'_, Numbers> {
        // A panic on another thread leaves the numbers whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The numbers of the open files where the system gives none (Windows): always the smallest free one
/// from 3 on.
#[cfg(any(not(unix), test))]
struct Numbers {
    /// This number and all above it are free,
    next: i32,
    /// and these below it: those that were closed.
    closed: BTreeSet<i32>,
}

#[cfg(any(not(unix), test))]
impl Default for Numbers {
    fn default() -> Numbers {
        // (Windows: the parent can have given some)
        #[cfg(windows)]
        let given = i32::try_from(ep9_platform::child::given_count()).unwrap_or(0);
        #[cfg(not(windows))]
        let given = 0;
        Numbers {
            next: given.max(3),
            closed: BTreeSet::new(),
        }
    }
}

#[cfg(any(not(unix), test))]
impl Numbers {
    fn take(&mut self) -> i32 {
        self.closed.pop_first().unwrap_or_else(|| {
            let n = self.next;
            self.next += 1;
            n
        })
    }

    fn give_back(&mut self, n: i32) {
        self.closed.insert(n);
    }
}

/// The most bytes of one read of the async forms: node's `kReadFileBufferLength`, and its
/// `kReadFileUnknownBufferLength` for a file with no size (a pipe, `/proc`).
const PIECE: usize = 512 * 1024;
pub(super) const PIECE_NO_SIZE: usize = 64 * 1024;

/// A whole file on its way: the bytes that came.
pub(super) struct Pieces {
    /// As long as the size of the file from the start (zero pages that the system gives at their
    /// first use); with no size it grows.
    bytes: Vec<u8>,
    /// The count of bytes that came.
    have: usize,
    /// 0: not known.
    size: usize,
}

impl Pieces {
    pub(super) fn new(size: u64) -> Pieces {
        let size = usize::try_from(size).unwrap_or(0);
        Pieces {
            bytes: vec![0; size],
            have: 0,
            size,
        }
    }

    /// Takes one more piece from `read`; true at the end: the size is reached (what another program
    /// appends meanwhile does not count), or no byte came.
    pub(super) fn next(&mut self, read: impl FnOnce(&mut [u8]) -> Result<usize>) -> Result<bool> {
        let most = if self.size == 0 {
            self.bytes.resize(self.have + PIECE_NO_SIZE, 0);
            PIECE_NO_SIZE
        } else {
            PIECE
        };
        let room = self.bytes.get_mut(self.have..).unwrap_or_default();
        let len = room.len().min(most);
        let n = read(room.get_mut(..len).unwrap_or_default())?;
        self.have += n;
        Ok(n == 0 || self.have == self.size)
    }

    /// Adds a piece that a thread read; true at the end.
    pub(super) fn add(&mut self, piece: &[u8]) -> bool {
        self.bytes.truncate(self.have);
        self.bytes.extend_from_slice(piece);
        self.have = self.bytes.len();
        piece.is_empty()
    }

    pub(super) fn end(mut self) -> Vec<u8> {
        self.bytes.truncate(self.have);
        self.bytes
    }
}

/// The error of a number with no file: EBADF (9 on unix; ERROR_INVALID_HANDLE on Windows).
fn no_file() -> Error {
    Error::from_raw_os_error(if cfg!(windows) { 6 } else { 9 })
}

/// The numbers of the files that the program left open are free again (unix: the system knows it).
#[cfg(not(unix))]
impl Drop for Files {
    fn drop(&mut self) {
        let mut numbers = self.numbers.lock();
        for (fd, _) in self.open.get_mut().iter().filter(|(fd, _)| **fd > 2) {
            numbers.give_back(*fd);
        }
    }
}

impl Files {
    /// How many async calls are under way: those with a callback, and those of promises.
    pub(crate) fn requests(&self) -> [usize; 2] {
        self.works.requests()
    }

    /// The open files of a runtime that takes its numbers from `numbers`.
    pub(crate) fn new(numbers: SharedNumbers) -> Files {
        Files {
            open: RefCell::default(),
            numbers,
            works: Works::default(),
            closes: RefCell::default(),
            room: Cell::default(),
            read_buf: Cell::default(),
        }
    }

    /// Reusable read scratch buffer of at least `len` bytes (allocated once per runtime).
    pub(super) fn take_read_buf(&self, len: usize) -> Vec<u8> {
        let mut buf: Vec<u8> = self.read_buf.take();
        if buf.len() < len {
            buf.resize(len, 0);
        }
        buf
    }

    /// Returns a read scratch buffer to the cache (capped at 64 KiB).
    pub(super) fn keep_read_buf(&self, buf: Vec<u8>) {
        if buf.capacity() <= 64 * 1024 {
            self.read_buf.set(buf);
        }
    }

    /// An empty list for the bytes of one write, with the room of the last one: a program that writes line by line
    /// asks the system's allocator once. [`Files::keep_room`] gives it back.
    pub(super) fn room(&self) -> Vec<u8> {
        self.room.take()
    }

    /// (see [`Files::room`])
    pub(super) fn keep_room(&self, mut room: Vec<u8>) {
        if room.capacity() <= MOST_ROOM {
            room.clear();
            self.room.set(room);
        }
    }

    /// The numbers, for a runtime on another thread of the program.
    pub(crate) fn numbers(&self) -> SharedNumbers {
        self.numbers.clone()
    }

    /// Keeps `file`; its number.
    pub(super) fn add(&self, file: File) -> i32 {
        #[cfg(unix)]
        let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
        #[cfg(not(unix))]
        let fd = self.numbers.lock().take();
        self.open.borrow_mut().insert(fd, Some(Arc::new(file)));
        fd
    }

    /// Closes `fd`.
    pub(super) fn close(&self, fd: i32) -> Result<()> {
        self.works.close(fd);
        let closes = self.closes(fd).wrapping_add(1);
        self.closes.borrow_mut().insert(fd, closes);
        if (0..3).contains(&fd) {
            self.get(fd)?;
            // (the borrow ends before the drop of the file)
            let old = self.open.borrow_mut().insert(fd, None);
            drop(old);
            return Ok(());
        }
        // (one of the parent)
        let _ = self.get(fd)?;
        let old = self.open.borrow_mut().remove(&fd);
        #[cfg(not(unix))]
        if old.is_some() {
            self.numbers.lock().give_back(fd);
        }
        old.map(drop).ok_or_else(no_file)
    }

    /// How many times `fd` was closed: another count is another file.
    pub(super) fn closes(&self, fd: i32) -> u32 {
        self.closes.borrow().get(&fd).copied().unwrap_or(0)
    }

    /// Whether the program has a file with this number open. (Windows: the system does not know our numbers.)
    pub(crate) fn has(&self, fd: i32) -> bool {
        self.get(fd).is_ok()
    }

    /// The file `fd`.
    pub(super) fn get(&self, fd: i32) -> Result<Arc<File>> {
        let known = self.open.borrow().get(&fd).cloned();
        match known {
            Some(file) => file.ok_or_else(no_file),
            None if (0..3).contains(&fd) => {
                let file = Arc::new(std_file(fd)?);
                self.open.borrow_mut().insert(fd, Some(Arc::clone(&file)));
                Ok(file)
            }
            None => self.other(fd),
        }
    }

    /// The file `fd`, which this module did not open: a descriptor that the parent of the process gave, or one of
    /// another part of the runtime, for this call only (`socket._handle.fd`).
    #[cold]
    fn other(&self, fd: i32) -> Result<Arc<File>> {
        let Ok(number) = usize::try_from(fd) else {
            return Err(no_file());
        };
        if let Some(file) = ep9_platform::child::given(number) {
            let file = Arc::new(File::from(file));
            self.open.borrow_mut().insert(fd, Some(Arc::clone(&file)));
            return Ok(file);
        }
        #[cfg(unix)]
        return Ok(Arc::new(ep9_os::socket::give::copy_of(fd)?.into()));
        #[cfg(not(unix))]
        Err(no_file())
    }

    /// Another part of the runtime takes the descriptor `fd`: this one does not close it.
    #[cfg(unix)]
    pub(in crate::node) fn give_up(&self, fd: i32) -> Option<std::os::fd::OwnedFd> {
        if fd < 3 {
            return None;
        }
        let file = self.open.borrow_mut().remove(&fd)??;
        match Arc::try_unwrap(file) {
            Ok(file) => Some(file.into()),
            // (a thread reads or writes it now, and closes it)
            Err(file) => file.try_clone().ok().map(Into::into),
        }
    }

    /// Reads into `buf` at `at`, or at the place of the file; the count of bytes (0: the end).
    pub(super) fn read(&self, fd: i32, buf: &mut [u8], at: Option<u64>) -> Result<usize> {
        read_of(&*self.get(fd)?, fd, buf, at)
    }

    /// The file `fd`, to be read as a whole from its place on.
    pub(super) fn whole(&self, fd: i32) -> Result<Whole> {
        let file = self.get(fd)?;
        let size = size_of_open(&file);
        Ok(Whole { file, fd, size })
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
        write_of(&file, fd, bytes, at)
    }
}

/// One read of the system from `file`, whose number is `fd`, at `at` or at its place.
pub(super) fn read_of(file: &File, fd: i32, buf: &mut [u8], at: Option<u64>) -> Result<usize> {
    match at {
        Some(at) if !is_std_pipe(fd) => read_result(again(|| read_at(file, buf, at))),
        _ => read_next(file, fd, buf),
    }
}

/// One write of the system to `file`, whose number is `fd`, at `at` or at its place.
pub(super) fn write_of(mut file: &File, fd: i32, bytes: &[u8], at: Option<u64>) -> Result<usize> {
    let r = again(|| match at {
        _ if is_std_pipe(fd) => ep9_os::files::write_pipe(file, bytes),
        Some(at) => write_at(file, bytes, at),
        None => file.write(bytes),
    });
    r.map_err(write_error)
}

/// May the bytes of one write to the pipe `file` go to the system in parts? Not to a socket or a named pipe of
/// Windows: there one write can be one message.
pub(super) fn in_parts(file: &File, fd: i32) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        let _ = fd;
        file.metadata().is_ok_and(|m| m.file_type().is_fifo())
    }
    #[cfg(windows)]
    {
        let _ = file;
        matches!(fd, 1 | 2)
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
/// the form that it wants (UTF-16). (Not `is_terminal` of std: that asks for the name of a pipe, and waits while a
/// thread reads it.)
fn is_console(fd: i32) -> bool {
    cfg!(windows) && ep9_os::fd_kind(fd) == ep9_os::FdKind::Tty
}

/// True for a stream of the process that is a pipe of Windows. The program that started this one opened it, maybe
/// for overlapped calls ([`ep9_os::files::read_pipe`]); it has no places.
fn is_std_pipe(fd: i32) -> bool {
    cfg!(windows) && ep9_os::fd_kind(fd) == ep9_os::FdKind::Pipe
}

/// The size of a regular file; 0 for any other kind (the end of its reads says where it ends).
pub(super) fn size_of(file: &File) -> u64 {
    match file.metadata() {
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    }
}

/// The size of a file that a program has opened. Windows: a pipe says that it is a file, with the bytes that wait
/// in it now as its size, and it waits with the answer while a thread reads it.
pub(super) fn size_of_open(file: &File) -> u64 {
    if cfg!(windows) && ep9_os::files::is_pipe(file, false) {
        return 0;
    }
    size_of(file)
}

/// One read of the system from the place of `file`, whose number is `fd`, on.
fn read_next(mut file: &File, fd: i32, buf: &mut [u8]) -> Result<usize> {
    read_result(again(|| {
        if is_console(fd) {
            std::io::stdin().lock().read(buf)
        } else if is_std_pipe(fd) {
            ep9_os::files::read_pipe(file, buf)
        } else {
            file.read(buf)
        }
    }))
}

/// An open file that is read as a whole, from its place on.
pub(super) struct Whole {
    file: Arc<File>,
    /// Its number; -1: it has none.
    fd: i32,
    size: u64,
}

impl Whole {
    pub(super) fn new(file: File) -> Whole {
        let size = size_of(&file);
        Whole {
            file: Arc::new(file),
            fd: -1,
            size,
        }
    }

    /// The size at the open; 0: not known.
    pub(super) fn size(&self) -> u64 {
        self.size
    }

    /// Reads until `buf` is full or the file ends; the count of bytes. One read for a file that did
    /// not change.
    pub(super) fn fill(&self, buf: &mut [u8]) -> Result<usize> {
        let mut have = 0;
        while let Some(room) = buf.get_mut(have..).filter(|r| !r.is_empty()) {
            match read_next(&self.file, self.fd, room)? {
                0 => break,
                n => have += n,
            }
        }
        Ok(have)
    }

    /// The bytes up to the size; all bytes of a file with no size.
    pub(super) fn bytes(&self) -> Result<Vec<u8>> {
        if self.size == 0 {
            return self.to_end();
        }
        let mut out: Vec<u8> = vec![0; usize::try_from(self.size).unwrap_or(0)];
        let n = self.fill(&mut out)?;
        out.truncate(n);
        Ok(out)
    }

    /// The bytes up to the end, also those that came behind the size meanwhile: node's binding reads
    /// a text in utf8 so.
    pub(super) fn to_end(&self) -> Result<Vec<u8>> {
        let mut out: Vec<u8> = Vec::new();
        if is_console(self.fd) || is_std_pipe(self.fd) {
            return Reads(self).read_to_end(&mut out).map(|_| out);
        }
        let size = usize::try_from(self.size).unwrap_or(0);
        if size > 0 {
            // (one byte more: a full buffer says that the file is longer than its size)
            out = vec![0; size + 1];
            let n = read_next(&self.file, self.fd, &mut out)?;
            out.truncate(n);
            if n == size {
                return Ok(out);
            }
        }
        read_result((&*self.file).read_to_end(&mut out)).map(|_| out)
    }
}

/// The reads of a stream of the process (see [`read_next`]).
struct Reads<'a>(&'a Whole);

impl std::io::Read for Reads<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        read_next(&self.0.file, self.0.fd, buf)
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
/// has the number that `checks::flags` makes of a text.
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

/// Would [`open`] wait for another program? A FIFO opens when its other end does.
pub(super) fn open_waits(path: &Path, flags: i32) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        let no_wait = if cfg!(target_os = "linux") { 0o4000 } else { 4 };
        // (a file that must be new is no FIFO)
        let new = FLAGS.creat | FLAGS.excl;
        flags & no_wait == 0
            && flags & new != new
            && std::fs::metadata(path).is_ok_and(|m| m.file_type().is_fifo())
    }
    #[cfg(windows)]
    {
        let _ = (path, flags);
        false
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// The room of a write is kept, with none of its bytes; that of a big one is not.
    #[test]
    fn the_room_of_a_write() {
        let files = Files::new(SharedNumbers::default());
        for (n, is_kept) in [
            (100, true),
            (MOST_ROOM, true),
            (MOST_ROOM + 1, false),
            (3, true),
        ] {
            let mut room = files.room();
            assert!(room.is_empty());
            room.reserve_exact(n);
            room.resize(n, 7);
            files.keep_room(room);
            let room = files.room();
            assert_eq!((room.len(), room.capacity() >= n), (0, is_kept));
            // (while one is out, another call gets a new one)
            assert_eq!(files.room().capacity(), 0);
        }
    }

    /// Always the smallest free number from 3 on, with a search in no list of the open files.
    #[test]
    fn the_numbers_of_open_files() {
        let mut numbers = Numbers::default();
        let mut open: BTreeSet<i32> = (0..50_000).map(|_| numbers.take()).collect();
        assert_eq!(
            (open.len(), open.first(), open.last()),
            (50_000, Some(&3), Some(&50_002))
        );
        for closed in [[40_000, 7], [3, 50_002], [4, 5]] {
            for n in closed {
                assert!(open.remove(&n));
                numbers.give_back(n);
            }
            let (a, b) = (numbers.take(), numbers.take());
            assert_eq!([a, b], [closed[0].min(closed[1]), closed[0].max(closed[1])]);
            open.extend([a, b]);
        }
        assert_eq!(numbers.take(), 50_003);
    }

    /// Two threads of a program: no number is given twice.
    #[test]
    fn the_threads_of_a_program_share_the_numbers() {
        let mine = SharedNumbers::default();
        let theirs = mine.clone();
        assert_eq!(mine.lock().take(), 3);
        let other = std::thread::spawn(move || {
            let n = theirs.lock().take();
            theirs.lock().give_back(n);
            n
        });
        assert_eq!(other.join().ok(), Some(4));
        assert_eq!(mine.lock().take(), 4);
        assert_eq!(SharedNumbers::default().lock().take(), 3);
    }

    /// The pieces of a file: at most 512 KB, up to the size; 64 KB up to the end with no size.
    #[test]
    fn the_pieces_of_a_file() {
        // The sizes of the reads, and the count of bytes, of a file with `size` that has `real` bytes.
        let run = |size: u64, real: usize, short: usize| {
            let (mut pieces, mut left, mut reads) = (Pieces::new(size), real, Vec::new());
            loop {
                let end = pieces.next(|buf| {
                    reads.push(buf.len());
                    let n = buf.len().min(left).min(short);
                    buf.iter_mut().take(n).for_each(|b| *b = 1);
                    left -= n;
                    Ok(n)
                });
                assert!(end.is_ok(), "{end:?}");
                if matches!(end, Ok(true)) {
                    break;
                }
            }
            let bytes = pieces.end();
            assert!(bytes.iter().all(|b| *b == 1));
            (reads, bytes.len())
        };
        let all = usize::MAX;
        assert_eq!(run(10, 10, all), (vec![10], 10));
        let (k, size) = (1024, 1_200_000);
        let rest = size - 1024 * k;
        assert_eq!(
            run(size as u64, size, all),
            (vec![512 * k, 512 * k, rest], size)
        );
        // The file grew: the read ends at the size. It got shorter: at the end.
        assert_eq!(run(size as u64, 2 * size, all).1, size);
        assert_eq!(run(size as u64, 5, all), (vec![512 * k, 512 * k], 5));
        // Short reads go on.
        assert_eq!(run(10, 10, 4), (vec![10, 6, 2], 10));
        // No size: until no byte comes.
        assert_eq!(run(0, 0, all), (vec![64 * k], 0));
        assert_eq!(run(0, 65 * k, all), (vec![64 * k; 3], 65 * k));
        let mut failed = Pieces::new(5);
        assert!(failed.next(|_| Err(no_file())).is_err());
    }
}
