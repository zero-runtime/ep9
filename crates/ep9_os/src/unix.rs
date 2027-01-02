//! Linux and macOS: the only unsafe code of the crate there. Every block is a call of the C library
//! with memory that this function owns.

use std::ffi::{CStr, CString};
use std::io::{Error, ErrorKind, Result};
use std::mem::{ManuallyDrop, MaybeUninit, size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::FromRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use libc::{c_char, c_int};

use crate::{Cpu, FdKind, Interface, Memory, TtyMode, Uname, Usage, User, Wait};

/// The result of a call that gives -1 and sets `errno`.
fn check(r: c_int) -> Result<c_int> {
    if r == -1 {
        Err(Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// Makes the call again after a signal (`EINTR`).
fn retry(mut call: impl FnMut() -> isize) -> Result<usize> {
    loop {
        if let Ok(n) = usize::try_from(call()) {
            return Ok(n);
        }
        let e = Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The text of a C string that the system gave (`None`: a null pointer).
///
/// # Safety
/// `p` is null or points to a string with a 0 at its end that lives until this returns.
unsafe fn text(p: *const c_char) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    // SAFETY: not null, and the caller says that it is a C string.
    Some(unsafe { CStr::from_ptr(p) }.to_bytes().to_vec())
}

// ---- files and terminals -------------------------------------------------------------------------

pub(crate) fn is_tty(fd: i32) -> bool {
    // SAFETY: isatty reads no memory of ours and takes any number.
    unsafe { clib::isatty(fd) == 1 }
}

pub(crate) fn fd_kind(fd: i32) -> FdKind {
    if fd < 0 {
        return FdKind::Unknown;
    }
    if is_tty(fd) {
        return FdKind::Tty;
    }
    // SAFETY: the `File` never closes the number (ManuallyDrop), and `metadata` only asks for the facts of
    // it: a number that is not open gives an error.
    let file = ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    match file.metadata().map(|m| m.file_type()) {
        Ok(t) if t.is_file() || t.is_char_device() => FdKind::File,
        Ok(t) if t.is_fifo() => FdKind::Pipe,
        Ok(t) if t.is_socket() => socket_kind(fd),
        _ => FdKind::Unknown,
    }
}

fn socket_kind(fd: i32) -> FdKind {
    // SAFETY: a sockaddr_storage of zeros is a valid value; getsockname fills it.
    let mut ss: libc::sockaddr_storage = unsafe { zeroed() };
    let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `ss` and `len` live for the call, and `len` is the size of `ss`.
    if unsafe { libc::getsockname(fd, (&raw mut ss).cast(), &raw mut len) } != 0 {
        return FdKind::Unknown;
    }
    let mut kind: c_int = 0;
    let mut len = size_of::<c_int>() as libc::socklen_t;
    // SAFETY: `kind` and `len` live for the call, and `len` is the size of `kind`.
    let r = unsafe {
        clib::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&raw mut kind).cast(),
            &raw mut len,
        )
    };
    let family = c_int::from(ss.ss_family);
    let inet = family == libc::AF_INET || family == libc::AF_INET6;
    match (r, kind) {
        (0, libc::SOCK_DGRAM) if inet => FdKind::Udp,
        (0, libc::SOCK_STREAM) if inet => FdKind::Tcp,
        (0, libc::SOCK_STREAM) if family == libc::AF_UNIX => FdKind::Pipe,
        _ => FdKind::Unknown,
    }
}

pub(crate) fn window_size(fd: i32) -> Result<(u32, u32)> {
    // SAFETY: a winsize of zeros is a valid value.
    let mut ws: libc::winsize = unsafe { zeroed() };
    // SAFETY: TIOCGWINSZ writes one winsize, and `ws` lives for the call.
    // (`syscall` is a name that std needs anyway: see `clib`)
    #[cfg(target_os = "linux")]
    let mut ask = || unsafe { libc::syscall(libc::SYS_ioctl, fd, libc::TIOCGWINSZ, &raw mut ws) };
    // SAFETY: as above.
    #[cfg(not(target_os = "linux"))]
    let mut ask = || unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &raw mut ws) };
    retry(|| ask() as isize)?;
    Ok((u32::from(ws.ws_col), u32::from(ws.ws_row)))
}

/// The terminal whose mode a program changed first, and its mode before: what the end of the process puts
/// back. Written once.
static FIRST: OnceLock<(i32, libc::termios)> = OnceLock::new();

/// The terminals in another mode than `Normal`: their mode before.
#[derive(Default)]
pub(crate) struct TtyModes(Vec<(i32, libc::termios)>);

fn set_termios(fd: i32, when: c_int, t: &libc::termios) -> Result<()> {
    // SAFETY: `t` is a whole termios that lives for the call.
    retry(|| unsafe { clib::tcsetattr(fd, when, t) } as isize).map(|_| ())
}

impl TtyModes {
    pub(crate) fn set(&mut self, fd: i32, mode: TtyMode) -> Result<()> {
        let old = self.0.iter().position(|m| m.0 == fd);
        let mut t = match old.and_then(|i| self.0.get(i)) {
            Some(m) => m.1,
            None if mode == TtyMode::Normal => return Ok(()),
            None => {
                let mut t = MaybeUninit::<libc::termios>::uninit();
                // SAFETY: tcgetattr writes one termios to `t`, which lives for the call.
                retry(|| unsafe { clib::tcgetattr(fd, t.as_mut_ptr()) } as isize)?;
                // SAFETY: the call before did not fail, so it wrote the value.
                unsafe { t.assume_init() }
            }
        };
        let before = t;
        match mode {
            TtyMode::Normal => {}
            TtyMode::Raw => {
                t.c_iflag &=
                    !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
                t.c_oflag |= libc::ONLCR;
                t.c_cflag |= libc::CS8;
                t.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
                t.c_cc[libc::VMIN] = 1;
                t.c_cc[libc::VTIME] = 0;
            }
            // SAFETY: cfmakeraw changes the termios that it gets.
            TtyMode::Io => unsafe { clib::cfmakeraw(&raw mut t) },
        }
        if mode != TtyMode::Normal && FIRST.set((fd, before)).is_ok() {
            clib::reset_ttys_at_exit();
        }
        set_termios(fd, libc::TCSADRAIN, &t)?;
        match (old, mode) {
            (Some(i), TtyMode::Normal) => {
                self.0.swap_remove(i);
            }
            (None, _) => self.0.push((fd, before)),
            _ => {}
        }
        Ok(())
    }
}

pub(crate) fn reset_ttys() {
    if let Some((fd, mode)) = FIRST.get() {
        // SAFETY: a whole termios that lives as long as the process.
        unsafe { clib::tcsetattr(*fd, libc::TCSANOW, mode) };
    }
}

pub(crate) fn prepare_terminal(_fd: i32) {}

// ---- reads and writes ----------------------------------------------------------------------------

/// Waits at most `ms` until `fd` is ready for `events` (`POLLIN` or `POLLOUT`; an error is ready too: the
/// next call gives it). -1: no limit.
fn wait_for(fd: i32, events: i16, ms: i32) -> bool {
    let mut p = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: one pollfd that lives for the call.
    let r = retry(|| unsafe { libc::poll(&raw mut p, 1, ms) } as isize);
    !matches!(r, Ok(0))
}

/// Nothing is remembered between two reads here.
#[derive(Default)]
pub(crate) struct Input(());

impl Input {
    pub(crate) fn read(&mut self, fd: i32, buf: &mut [u8]) -> Result<usize> {
        loop {
            // SAFETY: read writes at most `buf.len()` bytes to `buf`, which lives for the call.
            let r = retry(|| unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) });
            match r {
                // (a file that another process made non-blocking)
                Err(e) if e.kind() == ErrorKind::WouldBlock => wait_for(fd, libc::POLLIN, 100),
                r => return r,
            };
        }
    }
}

fn write_once(fd: i32, bytes: &[u8]) -> Result<usize> {
    // SAFETY: write reads at most `bytes.len()` bytes of `bytes`, which lives for the call.
    retry(|| unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) })
}

/// What is known about a file between two writes.
#[derive(Default)]
pub(crate) struct Output {
    #[cfg(not(target_os = "linux"))]
    room: room::Room,
}

impl Output {
    pub(crate) fn write_all(&mut self, fd: i32, mut bytes: &[u8]) -> Result<()> {
        #[cfg(not(target_os = "linux"))]
        self.room.forget();
        while !bytes.is_empty() {
            match write_once(fd, bytes) {
                Ok(n) => bytes = bytes.get(n..).unwrap_or_default(),
                // (a file that another process made non-blocking)
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait_for(fd, libc::POLLOUT, 100);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn write_now(&mut self, fd: i32, bytes: &[u8]) -> Result<usize> {
        if let Some(r) = write_with_flag(fd, bytes) {
            return none_if_full(r);
        }
        // (a file or a kernel that does not know the flag: `poll` says it for PIPE_BUF bytes)
        steps(bytes, |rest| {
            if !wait_for(fd, libc::POLLOUT, 0) {
                return Ok(0);
            }
            none_if_full(write_once(fd, rest.get(..libc::PIPE_BUF).unwrap_or(rest)))
        })
    }

    /// macOS has no flag for one write that does not wait (`send` takes `MSG_DONTWAIT` and waits all the same),
    /// and a non-blocking file would be one for every process that has it. So the system is asked for the room,
    /// but not again before that room is used up.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn write_now(&mut self, fd: i32, bytes: &[u8]) -> Result<usize> {
        steps(bytes, |rest| {
            let n = self.room.of(fd, rest.len())?;
            // (a short text goes as a whole or not at all, as the system does it: another process may write
            // to the same pipe)
            if n < rest.len().min(libc::PIPE_BUF) {
                return Ok(0);
            }
            let part = rest.get(..n).unwrap_or(rest);
            let n = none_if_full(write_once(fd, part))?;
            self.room.used(part.len(), n);
            Ok(n)
        })
    }

    pub(crate) fn write_some(&mut self, fd: i32, bytes: &[u8]) -> Result<usize> {
        loop {
            let n = self.write_now(fd, bytes)?;
            if n > 0 {
                return Ok(n);
            }
            #[cfg(not(target_os = "linux"))]
            if self.room.is_socket() {
                // (a part as large as its buffer: this returns when the reader has taken what was in it)
                self.room.forget();
                let part = bytes.get(..self.room.size()).unwrap_or(bytes);
                match none_if_full(write_once(fd, part))? {
                    0 => {}
                    n => return Ok(n),
                }
            }
            wait_for(fd, libc::POLLOUT, -1);
        }
    }
}

/// Calls `one` with the rest until it writes nothing, or all is written, or as much as an empty pipe takes
/// (more steps would write more because the reader takes some bytes meanwhile: node makes one try).
fn steps(bytes: &[u8], mut one: impl FnMut(&[u8]) -> Result<usize>) -> Result<usize> {
    let mut done = 0;
    while done < 1 << 16
        && let Some(rest) = bytes.get(done..).filter(|r| !r.is_empty())
    {
        match one(rest) {
            Ok(0) => break,
            Ok(n) => done += n,
            // The bytes before the error are written: the next call gives the error.
            Err(_) if done > 0 => break,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// How much a pipe or a socket of macOS takes with no wait.
#[cfg(not(target_os = "linux"))]
mod room {
    use super::{Result, c_int, check, size_of, wait_for, zeroed};

    /// The buffer of a pipe once writes made it grow (it has 16 KiB at first).
    const PIPE: usize = 1 << 16;
    /// The smallest buffer of a local socket.
    const SOCKET: usize = 1 << 13;

    #[derive(Default)]
    pub(super) struct Room {
        /// The bytes that have room for sure: the last answer, less what was written since. (The reader only
        /// makes the room larger. Another process with the same pipe can fill it: then a write waits.)
        left: usize,
        kind: Kind,
    }

    #[derive(Clone, Copy, Default)]
    enum Kind {
        #[default]
        Unknown,
        Pipe,
        /// `poll` says that it is ready if so many bytes have room, and the size of its buffer.
        Socket(usize, usize),
    }

    impl Room {
        pub(super) fn forget(&mut self) {
            self.left = 0;
        }

        /// `asked` bytes were written, and the system took `n`.
        pub(super) fn used(&mut self, asked: usize, n: usize) {
            self.left = if n == asked { self.left - n } else { 0 };
        }

        pub(super) fn is_socket(&self) -> bool {
            matches!(self.kind, Kind::Socket(..))
        }

        /// The buffer of the socket.
        pub(super) fn size(&self) -> usize {
            match self.kind {
                Kind::Socket(_, size) => size,
                _ => SOCKET,
            }
        }

        /// The bytes that have room, if `size` are to be written; 0: it is full. A chunk that is larger than
        /// the buffer of a socket gets 0 too: a thread writes it in larger steps.
        pub(super) fn of(&mut self, fd: i32, size: usize) -> Result<usize> {
            if self.left >= size {
                return Ok(self.left);
            }
            if let Kind::Unknown = self.kind {
                self.kind = match stat(fd)?.st_mode & libc::S_IFMT {
                    libc::S_IFIFO => Kind::Pipe,
                    // (another file: PIPE_BUF, what `poll` promises for a pipe)
                    _ => Kind::Socket(
                        option(fd, libc::SO_SNDLOWAT).unwrap_or(libc::PIPE_BUF),
                        option(fd, libc::SO_SNDBUF).unwrap_or(0).max(SOCKET),
                    ),
                };
            }
            self.left = match self.kind {
                // The size of a pipe is the count of the bytes in it.
                Kind::Pipe => PIPE.saturating_sub(stat(fd)?.st_size.try_into().unwrap_or(0)),
                Kind::Socket(low, _)
                    if size <= low.max(SOCKET) && wait_for(fd, libc::POLLOUT, 0) =>
                {
                    low
                }
                _ => 0,
            };
            Ok(self.left)
        }
    }

    fn stat(fd: i32) -> Result<libc::stat> {
        // SAFETY: a stat of zeros is a valid value.
        let mut s: libc::stat = unsafe { zeroed() };
        // SAFETY: `s` lives for the call.
        check(unsafe { libc::fstat(fd, &raw mut s) })?;
        Ok(s)
    }

    fn option(fd: i32, name: c_int) -> Option<usize> {
        let mut value: c_int = 0;
        let mut len = size_of::<c_int>() as libc::socklen_t;
        // SAFETY: `value` and `len` live for the call, and `len` is the size of `value`.
        let r = unsafe {
            let to = (&raw mut value).cast();
            libc::getsockopt(fd, libc::SOL_SOCKET, name, to, &raw mut len)
        };
        usize::try_from(value).ok().filter(|n| r == 0 && *n > 0)
    }
}

fn none_if_full(r: Result<usize>) -> Result<usize> {
    match r {
        Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(0),
        r => r,
    }
}

/// One write that never waits, by a flag for this one call. `None`: this file or this kernel does not know
/// the flag (a pipe has it since Linux 6.4), and nothing is written.
#[cfg(target_os = "linux")]
pub(crate) fn write_with_flag(fd: i32, bytes: &[u8]) -> Option<Result<usize>> {
    let part = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    // SAFETY: the memory of `bytes`, which lives for the call; a write only reads from it.
    unsafe { with_flag(fd, part, false) }
}

/// One read of the same kind: the error `WouldBlock` if nothing is there.
#[cfg(target_os = "linux")]
pub(crate) fn read_with_flag(fd: i32, buf: &mut [u8]) -> Option<Result<usize>> {
    let part = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // SAFETY: the memory of `buf`, which lives for the call.
    unsafe { with_flag(fd, part, true) }
}

/// # Safety
/// The memory `part` is good for a read, and if `read` is true also for a write.
#[cfg(target_os = "linux")]
unsafe fn with_flag(fd: i32, part: libc::iovec, read: bool) -> Option<Result<usize>> {
    let number = if read {
        libc::SYS_preadv2
    } else {
        libc::SYS_pwritev2
    };
    // (glibc has pwritev2 since 2.26 only, so this is the call of the kernel, with the offset in 2 halves)
    // SAFETY: one iovec, whose memory is good for the call (the caller). The offset -1 means the place of the
    // file itself.
    let r = retry(|| unsafe {
        let (one, place, high) = (1_i64, -1_i64, 0_i64);
        libc::syscall(
            number,
            i64::from(fd),
            &raw const part,
            one,
            place,
            high,
            libc::RWF_NOWAIT,
        ) as isize
    });
    match r.as_ref().map_err(Error::raw_os_error) {
        Err(Some(libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL | libc::ESPIPE)) => {}
        _ => return Some(r),
    }
    let flag = libc::MSG_DONTWAIT;
    // SAFETY: both use at most the memory `part` (the caller).
    let r = retry(|| unsafe {
        if read {
            libc::recv(fd, part.iov_base, part.iov_len, flag)
        } else {
            libc::send(fd, part.iov_base, part.iov_len, flag)
        }
    });
    match r.as_ref().map_err(Error::raw_os_error) {
        Err(Some(libc::ENOTSOCK)) => None,
        _ => Some(r),
    }
}

pub(crate) fn shutdown_write(fd: i32) {
    // SAFETY: shutdown reads no memory of ours; a number that is no socket gives an error.
    unsafe { libc::shutdown(fd, libc::SHUT_WR) };
}

/// `std::io::pipe`.
fn pipe() -> Result<(std::io::PipeReader, std::io::PipeWriter)> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::os::fd::OwnedFd;
        let mut fds = [0; 2];
        // SAFETY: pipe2 writes 2 numbers to `fds`, which lives for the call.
        check(unsafe { clib::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
        // SAFETY: the 2 numbers are new, and nobody else has them.
        let [from, to] = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
        Ok((from.into(), to.into()))
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    std::io::pipe()
}

/// Sets the current directory of the process.
pub(crate) fn set_current_dir(dir: &Path) -> Result<()> {
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: a C string that lives for the call.
    check(unsafe { clib::chdir(dir.as_ptr()) }).map(|_| ())
}

/// Waits for input on a file, and another thread can end the wait.
#[derive(Debug)]
pub struct Gate {
    /// A byte in this pipe ends the wait.
    bell: (std::io::PipeReader, std::io::PipeWriter),
    rung: AtomicBool,
}

impl Gate {
    pub fn new() -> Result<Gate> {
        Ok(Gate {
            bell: pipe()?,
            rung: AtomicBool::new(false),
        })
    }

    /// Ends the wait that lasts now, or the next one.
    pub fn cancel(&self) {
        if !self.rung.swap(true, Ordering::AcqRel) {
            use std::io::Write as _;
            // (one byte at most is in the pipe: the write does not block)
            let _ = (&self.bell.1).write_all(&[1]);
        }
    }

    /// Waits until `fd` has input, or its end, or [`Gate::cancel`].
    pub fn wait(&self, fd: i32) -> Result<Wait> {
        use std::io::Read as _;
        use std::os::fd::AsRawFd as _;
        let bell = self.bell.0.as_raw_fd();
        let (input, rung) = wait_for_input(fd, bell)?;
        if rung {
            let mut byte = [0];
            let _ = (&self.bell.0).read(&mut byte);
            self.rung.store(false, Ordering::Release);
            return Ok(Wait::Cancelled);
        }
        debug_assert!(input);
        Ok(Wait::Ready)
    }
}

/// Waits until `a` or `b` has input; which of them.
#[cfg(not(target_os = "macos"))]
fn wait_for_input(a: i32, b: i32) -> Result<(bool, bool)> {
    let one = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut p = [one(a), one(b)];
    // SAFETY: 2 pollfds that live for the call; -1: no time limit.
    retry(|| unsafe { libc::poll(p.as_mut_ptr(), 2, -1) } as isize)?;
    Ok((p[0].revents != 0, p[1].revents != 0))
}

/// The same with `select`: `poll` of macOS does not know devices, and a terminal is one. The sets are
/// bit fields of the size that the largest number needs, as `select` reads no more than that.
#[cfg(target_os = "macos")]
fn wait_for_input(a: i32, b: i32) -> Result<(bool, bool)> {
    unsafe extern "C" {
        // The variant with no limit of 1,024 numbers (`_DARWIN_UNLIMITED_SELECT` in sys/select.h).
        #[link_name = "select$DARWIN_EXTSN"]
        fn select_any(
            n: c_int,
            read: *mut i32,
            write: *mut i32,
            error: *mut i32,
            limit: *mut libc::timeval,
        ) -> c_int;
    }
    let max = a.max(b);
    let (Ok(top), Ok(ua), Ok(ub)) = (usize::try_from(max), usize::try_from(a), usize::try_from(b))
    else {
        return Err(Error::from_raw_os_error(libc::EBADF));
    };
    loop {
        let mut set: Vec<i32> = vec![0; top / 32 + 1];
        for fd in [ua, ub] {
            if let Some(w) = set.get_mut(fd / 32) {
                *w |= 1 << (fd % 32);
            }
        }
        // SAFETY: `set` has a bit for each number up to `max` and lives for the call; null: no other set
        // and no time limit.
        let r = unsafe {
            select_any(
                max + 1,
                set.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if r == -1 {
            let e = Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        let has = |fd: usize| set.get(fd / 32).is_some_and(|w| w & (1 << (fd % 32)) != 0);
        return Ok((has(ua), has(ub)));
    }
}

// ---- the facts of the system ---------------------------------------------------------------------

pub(crate) fn uname() -> Result<Uname> {
    // SAFETY: a utsname of zeros is a valid value.
    let mut u: libc::utsname = unsafe { zeroed() };
    // SAFETY: `u` lives for the call.
    check(unsafe { clib::uname(&raw mut u) })?;
    let field = |f: &[c_char]| {
        let bytes: Vec<u8> = f
            .iter()
            .map(|c| c.to_ne_bytes()[0])
            .take_while(|b| *b != 0)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(Uname {
        sysname: field(&u.sysname),
        release: field(&u.release),
        version: field(&u.version),
        machine: field(&u.machine),
    })
}

pub(crate) fn hostname() -> Result<String> {
    let mut buf = [0u8; 1025];
    // SAFETY: gethostname writes at most the length that it gets, one less than the buffer has: a 0 is at
    // the end.
    check(unsafe { clib::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) })?;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Ok(String::from_utf8_lossy(buf.get(..end).unwrap_or_default()).into_owned())
}

pub(crate) fn load_average() -> [f64; 3] {
    let mut l = [0.0; 3];
    // SAFETY: getloadavg writes at most 3 numbers to `l`, which lives for the call.
    unsafe { clib::getloadavg(l.as_mut_ptr(), 3) };
    l
}

/// The size of a page.
fn page() -> u64 {
    // SAFETY: sysconf reads no memory of ours.
    u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096)
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
type Resource = libc::__rlimit_resource_t;
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
type Resource = c_int;

/// The limit `resource` of this process, soft and hard (`None`: no limit).
fn limit(resource: Resource) -> Option<(Option<u64>, Option<u64>)> {
    let mut l = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one rlimit to `l`, which lives for the call.
    let r = unsafe { clib::getrlimit(resource, &raw mut l) };
    let value = |v| (v != libc::RLIM_INFINITY).then_some(v);
    (r == 0).then(|| (value(l.rlim_cur), value(l.rlim_max)))
}

/// libuv's `uv__get_rlimit_max_memory`: the smaller limit of the address space and of the data.
fn rlimit_memory() -> u64 {
    [libc::RLIMIT_AS, libc::RLIMIT_DATA]
        .into_iter()
        .filter_map(|r| limit(r)?.0)
        .min()
        .unwrap_or(0)
}

pub(crate) fn limits() -> Vec<crate::Limit> {
    let rows: &[(&'static str, Resource)] = &[
        ("core_file_size_blocks", libc::RLIMIT_CORE),
        ("data_seg_size_bytes", libc::RLIMIT_DATA),
        ("file_size_blocks", libc::RLIMIT_FSIZE),
        ("max_locked_memory_bytes", libc::RLIMIT_MEMLOCK),
        ("max_memory_size_bytes", libc::RLIMIT_RSS),
        ("open_files", libc::RLIMIT_NOFILE),
        ("stack_size_bytes", libc::RLIMIT_STACK),
        ("cpu_time_seconds", libc::RLIMIT_CPU),
        ("max_user_processes", libc::RLIMIT_NPROC),
        ("virtual_memory_bytes", libc::RLIMIT_AS),
    ];
    rows.iter()
        .filter_map(|(name, r)| limit(*r).map(|(soft, hard)| (*name, soft, hard)))
        .collect()
}

#[cfg(target_os = "linux")]
mod facts {
    use super::{Cpu, Memory, Result, page, rlimit_memory, zeroed};
    use crate::linux;

    pub(crate) fn uptime() -> Result<f64> {
        if let Some(s) = linux::uptime() {
            return Ok(s);
        }
        // SAFETY: a timespec of zeros is a valid value.
        let mut t: libc::timespec = unsafe { zeroed() };
        // SAFETY: `t` lives for the call.
        super::check(unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut t) })?;
        Ok(t.tv_sec as f64)
    }

    pub(crate) fn memory() -> Memory {
        linux::memory(rlimit_memory())
    }

    pub(crate) fn resident_memory() -> Result<u64> {
        linux::resident_pages().map(|n| n * page())
    }

    pub(crate) fn cpus() -> Result<Vec<Cpu>> {
        linux::cpus()
    }
}

#[cfg(target_os = "macos")]
mod facts {
    use std::ffi::CStr;
    use std::io::Error;
    use std::mem::size_of;

    use super::{Cpu, Memory, Result, page, rlimit_memory, zeroed};

    /// The value `name` of the system in a buffer of the caller; the count of its bytes.
    fn sysctl(name: &CStr, out: &mut [u8]) -> Result<usize> {
        let mut len = out.len();
        // SAFETY: `name` is a C string; `out` and `len` live for the call, and `len` is the size of `out`.
        super::check(unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                out.as_mut_ptr().cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        })?;
        Ok(len)
    }

    fn sysctl_u64(name: &CStr) -> Option<u64> {
        let mut b = [0u8; 8];
        (sysctl(name, &mut b).ok()? == 8).then(|| u64::from_ne_bytes(b))
    }

    pub(crate) fn uptime() -> Result<f64> {
        let mut b = [0u8; size_of::<libc::timeval>()];
        sysctl(c"kern.boottime", &mut b)?;
        // (a timeval starts with its seconds)
        let start = b.first_chunk::<8>().map_or(0, |s| i64::from_ne_bytes(*s));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Ok((now - start) as f64)
    }

    pub(crate) fn memory() -> Memory {
        // SAFETY: vm_statistics64 has only numbers: zeros are a valid value.
        let mut vm: libc::vm_statistics64 = unsafe { zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `vm` and `count` live for the call, and `count` is the size of `vm` in the unit of the
        // call.
        let r = unsafe {
            #[expect(
                deprecated,
                reason = "libc names another crate for it; the call is the same"
            )]
            libc::host_statistics64(
                libc::mach_host_self(),
                libc::HOST_VM_INFO64,
                (&raw mut vm).cast(),
                &raw mut count,
            )
        };
        let pages = |n: u64| {
            if r == libc::KERN_SUCCESS {
                n * page()
            } else {
                0
            }
        };
        let free = u64::from(vm.free_count);
        Memory {
            total: sysctl_u64(c"hw.memsize").unwrap_or(0),
            free: pages(free),
            available: pages(free + u64::from(vm.inactive_count) + u64::from(vm.purgeable_count)),
            constrained: rlimit_memory(),
        }
    }

    pub(crate) fn resident_memory() -> Result<u64> {
        // SAFETY: mach_task_basic_info has only numbers: zeros are a valid value.
        let mut info: libc::mach_task_basic_info = unsafe { zeroed() };
        let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
        // SAFETY: `info` and `count` live for the call, and `count` is the size of `info` in the unit of the
        // call.
        let r = unsafe {
            #[expect(
                deprecated,
                reason = "libc names another crate for it; the call is the same"
            )]
            libc::task_info(
                libc::mach_task_self(),
                libc::MACH_TASK_BASIC_INFO,
                (&raw mut info).cast(),
                &raw mut count,
            )
        };
        if r != libc::KERN_SUCCESS {
            return Err(Error::from_raw_os_error(libc::EINVAL));
        }
        Ok(info.resident_size)
    }

    pub(crate) fn cpus() -> Result<Vec<Cpu>> {
        let mut b = [0u8; 512];
        let n =
            sysctl(c"machdep.cpu.brand_string", &mut b).or_else(|_| sysctl(c"hw.model", &mut b))?;
        let name = b.get(..n).unwrap_or_default();
        let model = String::from_utf8_lossy(name.strip_suffix(&[0]).unwrap_or(name)).into_owned();
        // (Apple M machines do not say it; libuv gives 2,400 MHz for them)
        let speed = sysctl_u64(c"hw.cpufrequency").filter(|s| *s != 0);
        let speed_mhz = (speed.unwrap_or(2_400_000_000) / 1_000_000) as f64;
        let (mut count, mut size) = (0, 0);
        let mut list: libc::processor_info_array_t = std::ptr::null_mut();
        // SAFETY: the 3 results live for the call. The system makes the list.
        let r = unsafe {
            #[expect(
                deprecated,
                reason = "libc names another crate for it; the call is the same"
            )]
            libc::host_processor_info(
                libc::mach_host_self(),
                libc::PROCESSOR_CPU_LOAD_INFO,
                &raw mut count,
                &raw mut list,
                &raw mut size,
            )
        };
        if r != libc::KERN_SUCCESS || list.is_null() {
            return Err(Error::from_raw_os_error(libc::EINVAL));
        }
        // SAFETY: the call gave `size` numbers at `list`, which nobody else has.
        let ticks = unsafe { std::slice::from_raw_parts(list, size as usize) }.to_vec();
        // SAFETY: the list is ours to give back, with its size in bytes; nothing reads it any more.
        unsafe {
            #[expect(
                deprecated,
                reason = "libc names another crate for it; the call is the same"
            )]
            libc::vm_deallocate(
                libc::mach_task_self(),
                list as libc::vm_address_t,
                size as usize * size_of::<libc::integer_t>(),
            );
        }
        // (100 ticks in a second; the order is user, system, idle, nice)
        let ms =
            |t: &[i32], i: usize| f64::from(t.get(i).copied().unwrap_or(0).cast_unsigned()) * 10.0;
        let cpus = ticks
            .chunks(libc::CPU_STATE_MAX as usize)
            .take(count as usize);
        Ok(cpus
            .map(|t| Cpu {
                model: model.clone(),
                speed_mhz,
                user: ms(t, 0),
                sys: ms(t, 1),
                idle: ms(t, 2),
                nice: ms(t, 3),
                irq: 0.0,
            })
            .collect())
    }
}

pub(crate) use facts::{cpus, memory, resident_memory, uptime};

/// The address in `sa`, and the scope of an IPv6 one.
///
/// # Safety
/// `sa` is null or points to a socket address of the size that its family has.
unsafe fn address(sa: *const libc::sockaddr) -> Option<(IpAddr, Option<u32>)> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: not null; each address starts with its family.
    match c_int::from(unsafe { (*sa).sa_family }) {
        libc::AF_INET => {
            // SAFETY: the family says that it is a sockaddr_in.
            let a = unsafe { sa.cast::<libc::sockaddr_in>().read_unaligned() };
            let ip = Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes());
            Some((ip.into(), None))
        }
        libc::AF_INET6 => {
            // SAFETY: the family says that it is a sockaddr_in6.
            let a = unsafe { sa.cast::<libc::sockaddr_in6>().read_unaligned() };
            let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
            Some((ip.into(), Some(a.sin6_scope_id)))
        }
        _ => None,
    }
}

/// The hardware address in `sa`, if it is one.
///
/// # Safety
/// As [`address`].
unsafe fn hardware(sa: *const libc::sockaddr) -> Option<[u8; 6]> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: the caller's rule; each address starts with its family.
        if sa.is_null() || c_int::from(unsafe { (*sa).sa_family }) != libc::AF_PACKET {
            return None;
        }
        // SAFETY: the family says that it is a sockaddr_ll.
        let a = unsafe { sa.cast::<libc::sockaddr_ll>().read_unaligned() };
        a.sll_addr.first_chunk::<6>().copied()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: the caller's rule; each address starts with its family.
        if sa.is_null() || c_int::from(unsafe { (*sa).sa_family }) != libc::AF_LINK {
            return None;
        }
        // SAFETY: the family says that it is a sockaddr_dl.
        let a = unsafe { sa.cast::<libc::sockaddr_dl>().read_unaligned() };
        // The name of the interface comes first in sdl_data, then the address (`LLADDR`). A long name can
        // move it behind the 12 bytes of the struct: `sdl_len` says how long the whole is.
        let at = std::mem::offset_of!(libc::sockaddr_dl, sdl_data) + usize::from(a.sdl_nlen);
        if usize::from(a.sdl_alen) < 6 || at + 6 > usize::from(a.sdl_len) {
            return Some([0; 6]);
        }
        // SAFETY: the 6 bytes are inside of the address, whose length is `sdl_len`.
        Some(unsafe { sa.cast::<u8>().add(at).cast::<[u8; 6]>().read_unaligned() })
    }
}

pub(crate) fn interfaces() -> Result<Vec<Interface>> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` lives for the call; the list that it gives is ours until freeifaddrs.
    check(unsafe { clib::getifaddrs(&raw mut list) })?;
    let mut out: Vec<Interface> = Vec::new();
    let mut macs: Vec<(String, [u8; 6])> = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list, which is alive until freeifaddrs.
        let e = unsafe { &*at };
        at = e.ifa_next;
        let up = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
        if e.ifa_flags & up != up {
            continue;
        }
        // SAFETY: the name is a C string of the entry.
        let name = unsafe { text(e.ifa_name) }.unwrap_or_default();
        let name = String::from_utf8_lossy(&name).into_owned();
        // SAFETY: the addresses of an entry are null or have the size of their family.
        let (address, mac, mask) = unsafe {
            (
                address(e.ifa_addr),
                hardware(e.ifa_addr),
                address(e.ifa_netmask),
            )
        };
        if let Some(mac) = mac {
            macs.push((name, mac));
        } else if let Some((address, scope)) = address {
            let none: IpAddr = match address {
                IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
                IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
            };
            out.push(Interface {
                name,
                address,
                netmask: mask.map_or(none, |m| m.0),
                mac: [0; 6],
                internal: e.ifa_flags & libc::IFF_LOOPBACK as u32 != 0,
                scope,
            });
        }
    }
    // SAFETY: the list came from getifaddrs, and nothing points into it any more.
    unsafe { clib::freeifaddrs(list) };
    for i in &mut out {
        // (an alias `eth0:1` has the address of `eth0`)
        let own = |n: &str| {
            i.name
                .strip_prefix(n)
                .is_some_and(|r| r.is_empty() || (cfg!(target_os = "linux") && r.starts_with(':')))
        };
        if let Some((_, mac)) = macs.iter().rfind(|(n, _)| own(n)) {
            i.mac = *mac;
        }
    }
    Ok(out)
}

// ---- users, ids, priority ------------------------------------------------------------------------

/// Calls `f` (a `get...nam_r` or `get...uid_r`) with a buffer that grows until the entry fits. `None`: no
/// entry.
fn entry<T, R>(
    mut f: impl FnMut(*mut T, *mut c_char, usize, *mut *mut T) -> c_int,
    get: impl Fn(&T) -> R,
) -> Result<Option<R>> {
    let mut size = 2000;
    loop {
        let mut buf: Vec<c_char> = vec![0; size];
        let mut e = MaybeUninit::<T>::uninit();
        let mut found: *mut T = std::ptr::null_mut();
        match f(e.as_mut_ptr(), buf.as_mut_ptr(), size, &raw mut found) {
            0 if found.is_null() => return Ok(None),
            // SAFETY: the call says that it filled `e` (`found` points to it), and its texts are in `buf`,
            // which lives until this returns.
            0 => return Ok(Some(get(unsafe { &*found }))),
            libc::EINTR => {}
            libc::ERANGE if size < 1 << 24 => size *= 2,
            n => return Err(Error::from_raw_os_error(n)),
        }
    }
}

pub(crate) fn user() -> Result<User> {
    let id = ids_of_process().1;
    let found = entry(
        // SAFETY: `entry` gives an entry, a buffer with its size and a result, which live for the call.
        |e: *mut libc::passwd, buf, size, out| unsafe { clib::getpwuid_r(id, e, buf, size, out) },
        |p| {
            // SAFETY: the texts of a filled entry are null or C strings that live as long as its buffer.
            let (name, home, shell) =
                unsafe { (text(p.pw_name), text(p.pw_dir), text(p.pw_shell)) };
            User {
                uid: i64::from(p.pw_uid),
                gid: i64::from(p.pw_gid),
                name: name.unwrap_or_default(),
                home: home.unwrap_or_default(),
                shell,
            }
        },
    )?;
    found.ok_or_else(|| Error::from_raw_os_error(libc::ENOENT))
}

/// The user id and the effective one, the group id and the effective one.
fn ids_of_process() -> (u32, u32, u32, u32) {
    // SAFETY: these calls have no arguments and cannot fail.
    unsafe {
        (
            clib::getuid(),
            clib::geteuid(),
            clib::getgid(),
            clib::getegid(),
        )
    }
}

pub fn uid() -> u32 {
    ids_of_process().0
}

pub fn effective_uid() -> u32 {
    ids_of_process().1
}

pub fn gid() -> u32 {
    ids_of_process().2
}

pub fn effective_gid() -> u32 {
    ids_of_process().3
}

/// The groups of this process, with the effective one.
pub fn groups() -> Result<Vec<u32>> {
    // SAFETY: the size 0 only asks for the count.
    let n = check(unsafe { clib::getgroups(0, std::ptr::null_mut()) })?;
    let mut list = vec![0; usize::try_from(n).unwrap_or(0)];
    // SAFETY: getgroups writes at most `n` ids, the length of `list`.
    let n = check(unsafe { clib::getgroups(n, list.as_mut_ptr()) })?;
    list.truncate(usize::try_from(n).unwrap_or(0));
    if !list.contains(&effective_gid()) {
        list.push(effective_gid());
    }
    Ok(list)
}

/// A user or a group: its number or its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Id {
    Number(u32),
    Name(String),
}

/// The number of a user. `None`: no such user.
fn uid_of(id: &Id) -> Result<Option<u32>> {
    let name = match id {
        Id::Number(n) => return Ok(Some(*n)),
        Id::Name(name) => CString::new(name.as_str())?,
    };
    entry(
        // SAFETY: `name` is a C string; the rest as in `user`.
        |e: *mut libc::passwd, buf, size, out| unsafe {
            clib::getpwnam_r(name.as_ptr(), e, buf, size, out)
        },
        |p| p.pw_uid,
    )
}

/// The number of a group. `None`: no such group.
fn gid_of(id: &Id) -> Result<Option<u32>> {
    let name = match id {
        Id::Number(n) => return Ok(Some(*n)),
        Id::Name(name) => CString::new(name.as_str())?,
    };
    entry(
        // SAFETY: as in `uid_of`.
        |e: *mut libc::group, buf, size, out| unsafe {
            clib::getgrnam_r(name.as_ptr(), e, buf, size, out)
        },
        |g| g.gr_gid,
    )
}

/// Gives `id` to `call` as a number. False: there is no such user or group.
fn set_id(id: Result<Option<u32>>, call: impl Fn(u32) -> c_int) -> Result<bool> {
    match id? {
        Some(n) => check(call(n)).map(|_| true),
        None => Ok(false),
    }
}

/// Sets the user id. False: no such user (also in the 3 functions below).
pub fn set_uid(id: &Id) -> Result<bool> {
    // SAFETY: the call takes any number.
    set_id(uid_of(id), |n| unsafe { clib::setuid(n) })
}

pub fn set_effective_uid(id: &Id) -> Result<bool> {
    // SAFETY: the call takes any number.
    set_id(uid_of(id), |n| unsafe { clib::seteuid(n) })
}

pub fn set_gid(id: &Id) -> Result<bool> {
    // SAFETY: the call takes any number.
    set_id(gid_of(id), |n| unsafe { clib::setgid(n) })
}

pub fn set_effective_gid(id: &Id) -> Result<bool> {
    // SAFETY: the call takes any number.
    set_id(gid_of(id), |n| unsafe { clib::setegid(n) })
}

/// Sets the groups. `Err(Ok(i))`: the group at `i` is not there.
pub fn set_groups(groups: &[Id]) -> std::result::Result<(), std::result::Result<usize, Error>> {
    let mut list = Vec::with_capacity(groups.len());
    for (i, g) in groups.iter().enumerate() {
        list.push(gid_of(g).map_err(Err)?.ok_or(Ok(i))?);
    }
    // SAFETY: the call reads `list.len()` ids of `list`, which lives for the call.
    let r = unsafe { clib::setgroups(list.len() as _, list.as_ptr()) };
    check(r).map(|_| ()).map_err(Err)
}

/// Sets the groups to those of `user` and `extra`. `Err(Ok(true))`: no such user; `Err(Ok(false))`: no
/// such group.
pub fn init_groups(
    user: &Id,
    extra: &Id,
) -> std::result::Result<(), std::result::Result<bool, Error>> {
    let name = match user {
        Id::Name(n) => n.as_bytes().to_vec(),
        Id::Number(n) => entry(
            // SAFETY: as in `user`.
            |e: *mut libc::passwd, buf, size, out| unsafe {
                clib::getpwuid_r(*n, e, buf, size, out)
            },
            // SAFETY: the name of a filled entry is null or a C string that lives as long as its buffer.
            |p| unsafe { text(p.pw_name) }.unwrap_or_default(),
        )
        .map_err(Err)?
        .ok_or(Ok(true))?,
    };
    let gid = gid_of(extra).map_err(Err)?.ok_or(Ok(false))?;
    let name = CString::new(name).map_err(|e| Err(e.into()))?;
    // SAFETY: `name` is a C string that lives for the call.
    let r = unsafe { clib::initgroups(name.as_ptr(), gid as _) };
    check(r).map(|_| ()).map_err(Err)
}

pub(crate) fn priority(pid: i32) -> Result<i32> {
    // -1 is also a good result: only errno tells.
    let errno = {
        #[cfg(target_os = "macos")]
        // SAFETY: no arguments: the address of a value of this thread.
        let place = unsafe { libc::__error() };
        #[cfg(not(target_os = "macos"))]
        // SAFETY: as above.
        let place = unsafe { libc::__errno_location() };
        place
    };
    // SAFETY: the place of errno is valid for the life of the thread; getpriority reads no memory of ours.
    unsafe {
        *errno = 0;
        let r = clib::getpriority(libc::PRIO_PROCESS as _, pid as _);
        if r == -1 && *errno != 0 {
            return Err(Error::last_os_error());
        }
        Ok(r)
    }
}

pub(crate) fn set_priority(pid: i32, priority: i32) -> Result<()> {
    // SAFETY: setpriority reads no memory of ours.
    check(unsafe { clib::setpriority(libc::PRIO_PROCESS as _, pid as _, priority) }).map(|_| ())
}

// ---- this process --------------------------------------------------------------------------------

fn rusage(who: c_int) -> Result<libc::rusage> {
    // SAFETY: an rusage of zeros is a valid value.
    let mut u: libc::rusage = unsafe { zeroed() };
    // SAFETY: `u` lives for the call.
    check(unsafe { clib::getrusage(who, &raw mut u) })?;
    Ok(u)
}

fn us(t: libc::timeval) -> u64 {
    u64::try_from(t.tv_sec).unwrap_or(0) * 1_000_000 + u64::try_from(t.tv_usec).unwrap_or(0)
}

pub(crate) fn usage() -> Result<Usage> {
    let u = rusage(libc::RUSAGE_SELF)?;
    let n = |v: libc::c_long| u64::try_from(v).unwrap_or(0);
    // (macOS counts bytes, Linux KiB)
    let unit = if cfg!(target_os = "macos") { 1024 } else { 1 };
    Ok(Usage {
        user_us: us(u.ru_utime),
        system_us: us(u.ru_stime),
        max_rss_kib: n(u.ru_maxrss) / unit,
        shared_memory: n(u.ru_ixrss),
        unshared_data: n(u.ru_idrss),
        unshared_stack: n(u.ru_isrss),
        minor_faults: n(u.ru_minflt),
        major_faults: n(u.ru_majflt),
        swaps: n(u.ru_nswap),
        fs_reads: n(u.ru_inblock),
        fs_writes: n(u.ru_oublock),
        ipc_sent: n(u.ru_msgsnd),
        ipc_received: n(u.ru_msgrcv),
        signals: n(u.ru_nsignals),
        voluntary_switches: n(u.ru_nvcsw),
        involuntary_switches: n(u.ru_nivcsw),
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn thread_time() -> Result<(u64, u64)> {
    let u = rusage(libc::RUSAGE_THREAD)?;
    Ok((us(u.ru_utime), us(u.ru_stime)))
}

#[cfg(target_os = "macos")]
pub(crate) fn thread_time() -> Result<(u64, u64)> {
    // SAFETY: thread_basic_info has only numbers: zeros are a valid value.
    let mut info: libc::thread_basic_info = unsafe { zeroed() };
    let mut count = (size_of::<libc::thread_basic_info>() / size_of::<libc::integer_t>())
        as libc::mach_msg_type_number_t;
    // SAFETY: `info` and `count` live for the call, and `count` is the size of `info` in the unit of the
    // call. The port is one of the thread itself (pthread owns it, so nothing is to give back).
    let r = unsafe {
        libc::thread_info(
            libc::pthread_mach_thread_np(libc::pthread_self()),
            libc::THREAD_BASIC_INFO as u32,
            (&raw mut info).cast(),
            &raw mut count,
        )
    };
    if r != libc::KERN_SUCCESS {
        return Err(Error::from_raw_os_error(libc::EINVAL));
    }
    let us = |t: libc::time_value_t| {
        u64::try_from(t.seconds).unwrap_or(0) * 1_000_000
            + u64::try_from(t.microseconds).unwrap_or(0)
    };
    Ok((us(info.user_time), us(info.system_time)))
}

#[allow(
    clippy::useless_conversion,
    reason = "a mode is 16 bits on macOS and 32 on Linux"
)]
pub(crate) fn umask(mask: Option<u32>) -> u32 {
    /// Without a new mask the old one is set again: between the 2 calls it is 0 for the whole process.
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: umask takes any number and cannot fail.
    let old = unsafe { clib::umask(mask.unwrap_or(0) as libc::mode_t) };
    if mask.is_none() {
        // SAFETY: as above.
        unsafe { clib::umask(old) };
    }
    drop(one);
    u32::from(old)
}

pub(crate) fn parent_pid() -> i64 {
    // SAFETY: the call has no arguments and cannot fail.
    i64::from(unsafe { clib::getppid() })
}

#[cfg(target_os = "linux")]
pub(crate) fn shared_objects() -> Vec<String> {
    unsafe extern "C" fn one(
        info: *mut libc::dl_phdr_info,
        _size: usize,
        list: *mut libc::c_void,
    ) -> c_int {
        // SAFETY: dl_iterate_phdr gives an entry that lives for this call, and `list` is the Vec that
        // `shared_objects` passed; nothing else uses it meanwhile.
        let (name, list) = unsafe { (text((*info).dlpi_name), &mut *list.cast::<Vec<String>>()) };
        if let Some(name) = name.filter(|n| !n.is_empty()) {
            list.push(String::from_utf8_lossy(&name).into_owned());
        }
        0
    }
    let mut list: Vec<String> = Vec::new();
    // SAFETY: `one` has the form that the call wants, and `list` lives for the call.
    unsafe { libc::dl_iterate_phdr(Some(one), (&raw mut list).cast()) };
    list
}

#[cfg(target_os = "macos")]
pub(crate) fn shared_objects() -> Vec<String> {
    #[expect(
        deprecated,
        reason = "libc names another crate for it; the call is the same"
    )]
    // SAFETY: the count and the names are read-only; a number that is gone meanwhile gives null.
    (0..unsafe { libc::_dyld_image_count() })
        .filter_map(|i| unsafe { text(libc::_dyld_get_image_name(i)) })
        .map(|n| String::from_utf8_lossy(&n).into_owned())
        .collect()
}

pub(crate) fn glibc_version() -> Option<String> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: the call gives a C string of glibc that lives as long as the process.
        let v = unsafe { text(clib::gnu_get_libc_version()) };
        v.map(|v| String::from_utf8_lossy(&v).into_owned())
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    None
}

pub(crate) fn set_title(title: &str) {
    // (the name of the first thread is the name that `ps -o comm` and `top` show)
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/comm", title);
    let _ = title;
}

/// See [`crate::return_big_blocks`]: 128 KiB is the first value of glibc, which grows at the first `free`
/// of a bigger block unless it is set.
pub(crate) fn return_big_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: the call takes two numbers; glibc has a lock for it, so any thread can make it at any time.
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}

pub(crate) fn exit_now(status: i32) -> ! {
    reset_ttys();
    // SAFETY: the call takes a number and does not come back.
    unsafe { libc::_exit(status) }
}

// ---- the C library -------------------------------------------------------------------------------

/// Functions of the C library that few programs need, by the names and the types of the `libc` crate.
///
/// ```text
///  libc::getloadavg(..)   the loader of the system looks the name up at every start of ep9
///                         (about 500 instructions, also for a program that never calls it)
///  clib::getloadavg(..)   the first call looks it up (dlsym), and keeps the address
/// ```
///
/// Not for a signal handler, if it can be the first call: that one takes a lock of the loader.
pub(crate) mod clib {
    /// On glibc the names are looked up late. On macOS and with a static C library they are the functions of the
    /// `libc` crate.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    macro_rules! functions {
        ($from:ident: $(fn $name:ident($($arg:ident: $t:ty),*) $(-> $r:ty)?;)*) => {$(
            pub(crate) unsafe fn $name($($arg: $t),*) $(-> $r)? {
                type F = unsafe extern "C" fn($($t),*) $(-> $r)?;
                // The compiler checks the type; a constant that nobody reads links nothing.
                const _: F = $from::$name;
                static PLACE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
                let p = find(&PLACE, concat!(stringify!($name), "\0"));
                // SAFETY: `p` is the address of the C function with this name, whose type is `F` (checked
                // above). It stays loaded until the process ends.
                let f = unsafe { transmute::<*mut c_void, F>(p) };
                // SAFETY: the caller keeps the rules of the function.
                unsafe { f($($arg),*) }
            }
        )*};
    }

    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    macro_rules! functions {
        ($from:ident: $(fn $name:ident($($arg:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
            #[allow(unused_imports, reason = "some are for Linux only")]
            pub(crate) use $from::{$($name),*};
        };
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use std::{
        ffi::{CStr, c_void},
        mem::transmute,
        ptr::null_mut,
        sync::atomic::{AtomicPtr, Ordering},
    };

    /// The address in `place`, or that of `name` (with a 0 at its end). A C library with no such function ends
    /// the process: every glibc that Rust supports has all of them.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn find(place: &AtomicPtr<c_void>, name: &'static str) -> *mut c_void {
        let known = place.load(Ordering::Acquire);
        if !known.is_null() {
            return known;
        }
        let c_name = CStr::from_bytes_with_nul(name.as_bytes()).unwrap_or(c"");
        // SAFETY: the name is a C string that lives for the call.
        let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c_name.as_ptr()) };
        if p.is_null() {
            eprintln!(
                "ep9: the C library has no function {}",
                name.trim_end_matches('\0')
            );
            std::process::abort();
        }
        place.store(p, Ordering::Release);
        p
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    use libc::*;

    functions! { libc:
        fn cfmakeraw(t: *mut termios);
        fn bind(fd: c_int, to: *const sockaddr, size: socklen_t) -> c_int;
        fn chdir(dir: *const c_char) -> c_int;
        fn connect(fd: c_int, to: *const sockaddr, size: socklen_t) -> c_int;
        fn freeaddrinfo(list: *mut addrinfo);
        fn freeifaddrs(list: *mut ifaddrs);
        fn getaddrinfo(host: *const c_char, service: *const c_char, hints: *const addrinfo, out: *mut *mut addrinfo) -> c_int;
        fn getegid() -> gid_t;
        fn geteuid() -> uid_t;
        fn getgid() -> gid_t;
        fn getgrnam_r(name: *const c_char, e: *mut group, buf: *mut c_char, size: size_t, out: *mut *mut group) -> c_int;
        fn getgroups(n: c_int, list: *mut gid_t) -> c_int;
        fn gethostname(name: *mut c_char, size: size_t) -> c_int;
        fn getifaddrs(list: *mut *mut ifaddrs) -> c_int;
        fn getloadavg(list: *mut c_double, n: c_int) -> c_int;
        fn getnameinfo(from: *const sockaddr, size: socklen_t, host: *mut c_char, host_size: socklen_t, service: *mut c_char, service_size: socklen_t, flags: c_int) -> c_int;
        fn getppid() -> pid_t;
        fn getpriority(which: __priority_which_t, who: id_t) -> c_int;
        fn getpwnam_r(name: *const c_char, e: *mut passwd, buf: *mut c_char, size: size_t, out: *mut *mut passwd) -> c_int;
        fn getpwuid_r(id: uid_t, e: *mut passwd, buf: *mut c_char, size: size_t, out: *mut *mut passwd) -> c_int;
        fn getrlimit(what: __rlimit_resource_t, limit: *mut rlimit) -> c_int;
        fn getrusage(who: c_int, usage: *mut rusage) -> c_int;
        fn getsockopt(fd: c_int, level: c_int, name: c_int, to: *mut c_void, size: *mut socklen_t) -> c_int;
        fn getuid() -> uid_t;
        fn if_indextoname(index: c_uint, name: *mut c_char) -> *mut c_char;
        fn if_nametoindex(name: *const c_char) -> c_uint;
        fn initgroups(name: *const c_char, group: gid_t) -> c_int;
        fn isatty(fd: c_int) -> c_int;
        fn listen(fd: c_int, backlog: c_int) -> c_int;
        fn recv(fd: c_int, to: *mut c_void, size: size_t, flags: c_int) -> ssize_t;
        fn recvfrom(fd: c_int, to: *mut c_void, size: size_t, flags: c_int, from: *mut sockaddr, from_size: *mut socklen_t) -> ssize_t;
        fn sendmsg(fd: c_int, message: *const msghdr, flags: c_int) -> ssize_t;
        fn sendto(fd: c_int, from: *const c_void, size: size_t, flags: c_int, to: *const sockaddr, to_size: socklen_t) -> ssize_t;
        fn setegid(id: gid_t) -> c_int;
        fn seteuid(id: uid_t) -> c_int;
        fn setgid(id: gid_t) -> c_int;
        fn setgroups(n: size_t, list: *const gid_t) -> c_int;
        fn setpriority(which: __priority_which_t, who: id_t, priority: c_int) -> c_int;
        fn setsockopt(fd: c_int, level: c_int, name: c_int, from: *const c_void, size: socklen_t) -> c_int;
        fn setuid(id: uid_t) -> c_int;
        fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
        fn tcgetattr(fd: c_int, t: *mut termios) -> c_int;
        fn tcsetattr(fd: c_int, when: c_int, t: *const termios) -> c_int;
        fn umask(mask: mode_t) -> mode_t;
        fn uname(u: *mut utsname) -> c_int;
    }

    /// `atexit` of glibc: that name is a function of the part that is linked into each program. The `libc` crate
    /// does not have this one.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    mod more {
        use std::ffi::{c_int, c_void};

        unsafe extern "C" {
            pub(crate) fn __cxa_atexit(
                f: extern "C" fn(*mut c_void),
                arg: *mut c_void,
                library: *mut c_void,
            ) -> c_int;
        }
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    functions! { libc:
        fn gnu_get_libc_version() -> *const c_char;
        fn pipe2(to: *mut c_int, flags: c_int) -> c_int;
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    functions! { more:
        fn __cxa_atexit(f: extern "C" fn(*mut c_void), arg: *mut c_void, library: *mut c_void) -> c_int;
    }

    /// [`super::reset_ttys`] runs when the process ends with `exit`.
    pub(crate) fn reset_ttys_at_exit() {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        {
            extern "C" fn run(_: *mut c_void) {
                super::reset_ttys();
            }
            // SAFETY: `run` lives as long as the process and does not read its argument; null: it belongs to
            // no library that could go before.
            unsafe { __cxa_atexit(run, null_mut(), null_mut()) };
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        {
            extern "C" fn run() {
                super::reset_ttys();
            }
            // SAFETY: `run` is a function with no arguments that lives as long as the process.
            unsafe { libc::atexit(run) };
        }
    }
}

/// The calls of [`crate::folder`]: each one is about a name in an open folder.
pub(crate) mod at {
    use std::ffi::CStr;
    use std::fs::File;
    use std::io::{Error, Result};
    use std::mem::MaybeUninit;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};

    use libc::c_int;

    /// On Linux each call is one of the kernel: `libc::syscall` is a name that std needs in any case, and the
    /// loader of the system looks each other name up at every start of ep9 (see [`super::clib`]).
    ///
    /// # Safety
    /// `name`, `from` and `to` are C strings and `out` is a place for a `stat`, for the length of the call.
    #[cfg(target_os = "linux")]
    mod calls {
        use libc::{c_char, c_int, c_long, stat, syscall};

        pub(super) unsafe fn open(
            at: c_int,
            name: *const c_char,
            flags: c_int,
            mode: u32,
        ) -> isize {
            let (at, flags) = (c_long::from(at), c_long::from(flags));
            // SAFETY: the caller keeps the rules of the call.
            unsafe { syscall(libc::SYS_openat, at, name, flags, c_long::from(mode)) as isize }
        }

        pub(super) unsafe fn make_folder(at: c_int, name: *const c_char, mode: u32) -> isize {
            let (at, mode) = (c_long::from(at), c_long::from(mode));
            // SAFETY: as in `open`.
            unsafe { syscall(libc::SYS_mkdirat, at, name, mode) as isize }
        }

        pub(super) unsafe fn rename(at: c_int, from: *const c_char, to: *const c_char) -> isize {
            let (at, flags) = (c_long::from(at), 0 as c_long);
            // SAFETY: as in `open`.
            unsafe { syscall(libc::SYS_renameat2, at, from, at, to, flags) as isize }
        }

        pub(super) unsafe fn remove(at: c_int, name: *const c_char, flags: c_int) -> isize {
            let (at, flags) = (c_long::from(at), c_long::from(flags));
            // SAFETY: as in `open`.
            unsafe { syscall(libc::SYS_unlinkat, at, name, flags) as isize }
        }

        pub(super) unsafe fn info(at: c_int, name: *const c_char, out: *mut stat) -> isize {
            let flags = c_long::from(libc::AT_SYMLINK_NOFOLLOW);
            // SAFETY: as in `open`. (The struct of the C library is that of the kernel: 64 bits.)
            unsafe { syscall(libc::SYS_newfstatat, c_long::from(at), name, out, flags) as isize }
        }
    }

    /// The functions of the C library.
    ///
    /// # Safety
    /// As those for Linux.
    #[cfg(not(target_os = "linux"))]
    mod calls {
        use libc::{c_char, c_int, c_uint, stat};

        pub(super) unsafe fn open(
            at: c_int,
            name: *const c_char,
            flags: c_int,
            mode: u32,
        ) -> isize {
            // SAFETY: the caller keeps the rules of the call.
            unsafe { libc::openat(at, name, flags, mode as c_uint) as isize }
        }

        pub(super) unsafe fn make_folder(at: c_int, name: *const c_char, mode: u32) -> isize {
            // SAFETY: as in `open`.
            unsafe { libc::mkdirat(at, name, mode as libc::mode_t) as isize }
        }

        pub(super) unsafe fn rename(at: c_int, from: *const c_char, to: *const c_char) -> isize {
            // SAFETY: as in `open`.
            unsafe { libc::renameat(at, from, at, to) as isize }
        }

        pub(super) unsafe fn remove(at: c_int, name: *const c_char, flags: c_int) -> isize {
            // SAFETY: as in `open`.
            unsafe { libc::unlinkat(at, name, flags) as isize }
        }

        pub(super) unsafe fn info(at: c_int, name: *const c_char, out: *mut stat) -> isize {
            // SAFETY: as in `open`.
            unsafe { libc::fstatat(at, name, out, libc::AT_SYMLINK_NOFOLLOW) as isize }
        }
    }

    /// Opens `name` in `folder` (`None`: in the current folder of the process). `mode`: the rights of a file
    /// that the call makes.
    pub(crate) fn open(
        folder: Option<&File>,
        name: &CStr,
        flags: c_int,
        mode: u32,
    ) -> Result<File> {
        let at = folder.map_or(libc::AT_FDCWD, |f| f.as_raw_fd());
        // SAFETY: `name` is a C string that lives until the call ends.
        let new = super::retry(|| unsafe { calls::open(at, name.as_ptr(), flags, mode) })?;
        let new = c_int::try_from(new).map_err(|_| Error::from_raw_os_error(libc::EBADF))?;
        // SAFETY: the call made this file number, and nothing else has it.
        Ok(unsafe { File::from_raw_fd(new) })
    }

    pub(crate) fn make_folder(folder: &File, name: &CStr, mode: u32) -> Result<()> {
        let at = folder.as_raw_fd();
        // SAFETY: `name` is a C string that lives until the call ends.
        super::retry(|| unsafe { calls::make_folder(at, name.as_ptr(), mode) }).map(|_| ())
    }

    /// Gives `from` the name `to`, in the same folder. The file that had the name goes away.
    pub(crate) fn rename(folder: &File, from: &CStr, to: &CStr) -> Result<()> {
        let at = folder.as_raw_fd();
        // SAFETY: both are C strings that live until the call ends.
        super::retry(|| unsafe { calls::rename(at, from.as_ptr(), to.as_ptr()) }).map(|_| ())
    }

    /// Takes a name away: of a file or a link, or (`AT_REMOVEDIR`) of an empty folder.
    pub(crate) fn remove(folder: &File, name: &CStr, flags: c_int) -> Result<()> {
        let at = folder.as_raw_fd();
        // SAFETY: `name` is a C string that lives until the call ends.
        super::retry(|| unsafe { calls::remove(at, name.as_ptr(), flags) }).map(|_| ())
    }

    /// The numbers of `name` itself, not of what a link names.
    pub(crate) fn info(folder: &File, name: &CStr) -> Result<libc::stat> {
        let at = folder.as_raw_fd();
        let mut out = MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `name` is a C string, and `out` has the size and the alignment of the struct that the call
        // writes; both live until it ends.
        super::retry(|| unsafe { calls::info(at, name.as_ptr(), out.as_mut_ptr()) })?;
        // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
        Ok(unsafe { out.assume_init() })
    }

    /// Whether the volume of `folder` says who owns a file.
    #[cfg(target_os = "macos")]
    pub(crate) fn keeps_owners(folder: &File) -> Result<bool> {
        let at = folder.as_raw_fd();
        // SAFETY: the file number is open, and `owners` gives the place for the struct.
        owners(|out| unsafe { libc::fstatfs(at, out) })
    }

    /// The same for the volume that has `path`.
    #[cfg(target_os = "macos")]
    pub(crate) fn keeps_owners_at(path: &CStr) -> Result<bool> {
        // SAFETY: `path` is a C string that lives until the call ends, and `owners` gives the place for the struct.
        owners(|out| unsafe { libc::statfs(path.as_ptr(), out) })
    }

    /// `call` fills in the struct, or gives -1.
    #[cfg(target_os = "macos")]
    fn owners(mut call: impl FnMut(*mut libc::statfs) -> c_int) -> Result<bool> {
        let mut out = MaybeUninit::<libc::statfs>::zeroed();
        super::retry(|| call(out.as_mut_ptr()) as isize)?;
        // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
        let flags = unsafe { out.assume_init() }.f_flags;
        Ok(flags & libc::MNT_IGNORE_OWNERSHIP.cast_unsigned() == 0)
    }

    /// The next rows of names of `folder` (`getdents64`); 0 bytes at the end.
    #[cfg(target_os = "linux")]
    pub(crate) fn rows(folder: &File, room: &mut [u8]) -> Result<usize> {
        let fd = libc::c_long::from(folder.as_raw_fd());
        let (at, len) = (room.as_mut_ptr(), room.len());
        // SAFETY: the kernel writes at most `len` bytes to `at`, the start of `room`, which nothing else uses
        // until the call ends.
        super::retry(|| unsafe { libc::syscall(libc::SYS_getdents64, fd, at, len) as isize })
    }

    /// The names of an open folder, one after the other.
    #[cfg(not(target_os = "linux"))]
    #[derive(Debug)]
    pub(crate) struct Names(std::ptr::NonNull<libc::DIR>);

    // SAFETY: the C library ties the stream to no thread, and only `next` (`&mut self`) and the drop use it: never
    // two threads at the same time.
    #[cfg(not(target_os = "linux"))]
    unsafe impl Send for Names {}
    // SAFETY: as above: no function takes `&Names`.
    #[cfg(not(target_os = "linux"))]
    unsafe impl Sync for Names {}

    #[cfg(not(target_os = "linux"))]
    impl Drop for Names {
        fn drop(&mut self) {
            // SAFETY: `of` made the stream, and nothing uses it after this.
            unsafe { libc::closedir(self.0.as_ptr()) };
        }
    }

    #[cfg(not(target_os = "linux"))]
    impl Names {
        pub(crate) fn of(folder: &File) -> Result<Names> {
            use std::os::fd::IntoRawFd as _;
            let own = folder.try_clone()?;
            // SAFETY: the number is that of an open folder.
            let stream = unsafe { libc::fdopendir(own.as_raw_fd()) };
            let stream = std::ptr::NonNull::new(stream).ok_or_else(Error::last_os_error)?;
            // (The stream closes the number from now on.)
            let _ = own.into_raw_fd();
            Ok(Names(stream))
        }

        /// A name and its kind (`d_type`); `None` at the end.
        pub(crate) fn next(&mut self) -> Result<Option<(Vec<u8>, u8)>> {
            // SAFETY: the place of errno is valid for the life of the thread.
            unsafe { *libc::__error() = 0 };
            // SAFETY: the stream is open, and `&mut self` keeps every other use of it out.
            let row = unsafe { libc::readdir(self.0.as_ptr()) };
            if row.is_null() {
                let e = Error::last_os_error();
                return if e.raw_os_error() == Some(0) {
                    Ok(None)
                } else {
                    Err(e)
                };
            }
            // SAFETY: a row that is not null has a kind and a name with a 0 at its end, and it stays until the
            // next call on the stream.
            let (kind, name) = unsafe {
                let name = CStr::from_ptr((&raw const (*row).d_name).cast());
                ((*row).d_type, name.to_bytes().to_vec())
            };
            Ok(Some((name, kind)))
        }
    }
}
