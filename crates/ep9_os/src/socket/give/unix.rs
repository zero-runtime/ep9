//! [`super`] on Linux and macOS. Each unsafe block is a call of the system with memory that this function owns
//! or borrows for the call.

use std::ffi::{c_int, c_void};
use std::io::{Error, ErrorKind, Result};
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd};

use super::Kind;

/// A call by its number on Linux: the loader of the system looks no more names up at the start of ep9.
macro_rules! call {
    ($number:ident, $name:ident($($arg:expr),*)) => {{
        #[cfg(target_os = "linux")]
        let r = libc::syscall(libc::$number, $($arg),*) as isize;
        #[cfg(not(target_os = "linux"))]
        let r = libc::$name($($arg),*) as isize;
        r
    }};
}

/// Makes the call again after a signal.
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

fn set_flag(fd: c_int, get: c_int, set: c_int, flag: c_int) -> Result<()> {
    // SAFETY: the calls take numbers only.
    let old = retry(|| unsafe { libc::fcntl(fd, get) } as isize)? as c_int;
    // SAFETY: as above.
    retry(|| unsafe { libc::fcntl(fd, set, old | flag) } as isize).map(|_| ())
}

/// The bytes that wait in one direction. macOS has room for 8 KiB only: a child would wait for its parent, and the
/// other way round, 8 times as often as in node.
#[cfg(not(target_os = "linux"))]
const ROOM: c_int = 65536;
/// `poll` says that a write has room if so many bytes have it: a program that asks before each write (stdout of ep9
/// does) asks once for so many bytes.
#[cfg(not(target_os = "linux"))]
const READY: c_int = ROOM / 4;

/// Two local sockets that are connected with each other (`uv_socketpair`). The first one is for this process: it
/// never blocks. The second one is for a child, and it blocks. No program that this process starts gets one of them
/// by chance.
pub fn pair() -> Result<(OwnedFd, OwnedFd)> {
    let mut fds: [c_int; 2] = [-1; 2];
    let kind = libc::SOCK_STREAM;
    #[cfg(target_os = "linux")]
    let kind = kind | libc::SOCK_CLOEXEC;
    // SAFETY: the call writes 2 numbers to `fds`, which lives for it.
    retry(|| unsafe {
        call!(
            SYS_socketpair,
            socketpair(libc::AF_UNIX, kind, 0, fds.as_mut_ptr())
        )
    })?;
    // SAFETY: the 2 numbers are new, and nobody else has them.
    let [near, far] = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    #[cfg(not(target_os = "linux"))]
    for end in [&near, &far] {
        set_flag(
            end.as_raw_fd(),
            libc::F_GETFD,
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        )?;
        for (option, size) in [
            (libc::SO_SNDBUF, ROOM),
            (libc::SO_RCVBUF, ROOM),
            (libc::SO_SNDLOWAT, READY),
        ] {
            // SAFETY: the call reads one number that lives for it. (An error leaves the smaller room.)
            unsafe {
                libc::setsockopt(
                    end.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const size).cast(),
                    size_of::<c_int>() as u32,
                );
            }
        }
    }
    set_flag(
        near.as_raw_fd(),
        libc::F_GETFL,
        libc::F_SETFL,
        libc::O_NONBLOCK,
    )?;
    Ok((near, far))
}

/// The most descriptors that one read takes. (libuv: 64. One message of node has one.)
const MOST: usize = 64;

/// Room for the control part of a message, aligned for its header.
#[repr(align(8))]
struct Control([u8; 16 + MOST * size_of::<c_int>() + 16]);

/// Writes `bytes` to the local socket `s`, and `give` goes with the first of them: the count of bytes that the
/// system took. An error of the kind `WouldBlock`: it took nothing. With no byte nothing goes.
pub fn send(s: BorrowedFd<'_>, bytes: &[u8], give: Option<BorrowedFd<'_>>) -> Result<usize> {
    let mut part = libc::iovec {
        iov_base: bytes.as_ptr().cast::<c_void>().cast_mut(),
        iov_len: bytes.len(),
    };
    // SAFETY: the struct is numbers and pointers, and 0 is a value of each.
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    let mut control = Control([0; _]);
    if let Some(fd) = give {
        let len = size_of::<c_int>() as u32;
        // SAFETY: CMSG_SPACE only counts.
        let space = unsafe { libc::CMSG_SPACE(len) };
        message.msg_control = control.0.as_mut_ptr().cast();
        message.msg_controllen = space as _;
        // SAFETY: `control` is larger than `space` and aligned for the header, so the first header and one number
        // behind it are inside it.
        unsafe {
            let header = libc::CMSG_FIRSTHDR(&raw const message);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(len) as _;
            libc::CMSG_DATA(header)
                .cast::<c_int>()
                .write_unaligned(fd.as_raw_fd());
        }
    }
    // SAFETY: `message` and all that it points to live for the call. (The process ignores SIGPIPE: std sets it.)
    retry(|| unsafe { call!(SYS_sendmsg, sendmsg(s.as_raw_fd(), &raw const message, 0)) })
}

/// Reads from the local socket `s` to `to`: the count of bytes, 0 at the end. The descriptors that came with them go
/// to the end of `got`; no program that this process starts gets one of them.
pub fn receive(s: BorrowedFd<'_>, to: &mut [u8], got: &mut Vec<OwnedFd>) -> Result<usize> {
    let mut part = libc::iovec {
        iov_base: to.as_mut_ptr().cast(),
        iov_len: to.len(),
    };
    let mut control = Control([0; _]);
    // SAFETY: the struct is numbers and pointers, and 0 is a value of each.
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &raw mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.0.as_mut_ptr().cast();
    message.msg_controllen = control.0.len() as _;
    let flags: c_int = 0;
    #[cfg(target_os = "linux")]
    let flags = flags | libc::MSG_CMSG_CLOEXEC;
    // SAFETY: `message` and all that it points to live for the call.
    let n =
        retry(|| unsafe { call!(SYS_recvmsg, recvmsg(s.as_raw_fd(), &raw mut message, flags)) })?;
    // SAFETY: the system wrote `msg_controllen` bytes of whole headers to `control`, which lives here.
    let mut header = unsafe { libc::CMSG_FIRSTHDR(&raw const message) };
    while !header.is_null() {
        // SAFETY: a header of the list, as above.
        let (level, kind, len) = unsafe {
            let h = &*header;
            (h.cmsg_level, h.cmsg_type, h.cmsg_len as usize)
        };
        if level == libc::SOL_SOCKET && kind == libc::SCM_RIGHTS {
            // SAFETY: CMSG_LEN only counts; the data of the header starts behind it.
            let (head, data) = unsafe { (libc::CMSG_LEN(0) as usize, libc::CMSG_DATA(header)) };
            for i in 0..len.saturating_sub(head) / size_of::<c_int>() {
                // SAFETY: the system wrote so many numbers. Each one is a new descriptor that nobody else has.
                let fd =
                    unsafe { OwnedFd::from_raw_fd(data.cast::<c_int>().add(i).read_unaligned()) };
                #[cfg(not(target_os = "linux"))]
                set_flag(
                    fd.as_raw_fd(),
                    libc::F_GETFD,
                    libc::F_SETFD,
                    libc::FD_CLOEXEC,
                )?;
                got.push(fd);
            }
        }
        // SAFETY: as for the first header.
        header = unsafe { libc::CMSG_NXTHDR(&raw const message, header) };
    }
    Ok(n)
}

/// Another descriptor for what the program knows as the number `fd`. An error if that number is not open.
pub fn copy_of(fd: i32) -> Result<OwnedFd> {
    // SAFETY: the call takes numbers only.
    let new = retry(|| unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) } as isize)?;
    // SAFETY: the system made it in this call, so nobody else has it.
    Ok(unsafe { OwnedFd::from_raw_fd(new as c_int) })
}

/// What the descriptor `s` is.
pub fn kind_of(s: BorrowedFd<'_>) -> Kind {
    match crate::sys::fd_kind(s.as_raw_fd()) {
        crate::FdKind::Tcp => Kind::Tcp,
        crate::FdKind::Udp => Kind::Udp,
        crate::FdKind::Pipe if is_socket(s) => Kind::Local,
        _ => Kind::Other,
    }
}

/// (a FIFO is a pipe too, and it has no type of a socket)
fn is_socket(s: BorrowedFd<'_>) -> bool {
    let mut kind: c_int = 0;
    let mut len = size_of::<c_int>() as libc::socklen_t;
    let to = (&raw mut kind).cast::<c_void>();
    let fd = s.as_raw_fd();
    // SAFETY: `kind` and `len` live for the call, and `len` is the size of `kind`.
    let r = unsafe {
        call!(
            SYS_getsockopt,
            getsockopt(fd, libc::SOL_SOCKET, libc::SO_TYPE, to, &raw mut len)
        )
    };
    r == 0
}
