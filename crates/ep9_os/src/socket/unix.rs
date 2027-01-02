//! [`super`] on Linux and macOS. Each unsafe block is a call of the C library with memory that this function
//! owns or borrows for the call.

use std::ffi::{CStr, CString, c_int, c_void};
use std::io::{Error, ErrorKind, IoSlice, Result};
use std::mem::{MaybeUninit, offset_of, size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::ptr::{null, null_mut};

use libc::{sockaddr_in, sockaddr_in6, sockaddr_storage, sockaddr_un, socklen_t};

use super::{BindFlags, Borrowed, Family, KeepAlive, NameError};
use crate::sys::clib;

pub(super) fn invalid() -> Error {
    Error::from_raw_os_error(libc::EINVAL)
}

/// The number that a call gave, or its error.
pub(super) fn check(r: c_int) -> Result<c_int> {
    if r < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// `len` of a struct that this file made: it is small.
pub(super) fn small<T>() -> socklen_t {
    size_of::<T>() as socklen_t
}

/// A new socket of the kind `kind` that never blocks.
pub(super) fn open(family: c_int, kind: c_int) -> Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    {
        let kind = kind | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
        // SAFETY: the call takes numbers only.
        let fd = check(unsafe { clib::socket(family, kind, 0) })?;
        // SAFETY: the number is new, and nobody else has it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: the call takes numbers only.
        let fd = check(unsafe { clib::socket(family, kind, 0) })?;
        // SAFETY: the number is new, and nobody else has it.
        let s = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: the calls take numbers only, and `s` is open.
        check(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) })?;
        never_blocks(fd)?;
        Ok(s)
    }
}

fn never_blocks(fd: c_int) -> Result<()> {
    // SAFETY: the calls take numbers only; one that is not open gives an error.
    let flags = check(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
    if flags & libc::O_NONBLOCK == 0 {
        // SAFETY: as above.
        check(unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    }
    Ok(())
}

pub(super) fn tcp(v6: bool) -> Result<OwnedFd> {
    let family = if v6 { libc::AF_INET6 } else { libc::AF_INET };
    open(family, libc::SOCK_STREAM)
}

/// A new local socket (AF_UNIX) that never blocks.
pub fn unix() -> Result<OwnedFd> {
    open(libc::AF_UNIX, libc::SOCK_STREAM)
}

/// The socket `s` never blocks from now on.
pub fn stop_blocking(s: Borrowed<'_>) -> Result<()> {
    never_blocks(s.as_raw_fd())
}

/// The descriptor `fd` that the program has from somewhere else: from now on it never blocks, and the value
/// closes it. No program that this one starts gets it by itself.
///
/// A program that gives the number of a file that it goes on using closes that file. node does the same.
pub fn adopt(fd: i32) -> Result<OwnedFd> {
    never_blocks(fd)?;
    if fd > 2 {
        // SAFETY: the calls take numbers only, and the descriptor is open.
        unsafe {
            let flags = check(libc::fcntl(fd, libc::F_GETFD))?;
            check(libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC))?;
        }
    }
    // SAFETY: `never_blocks` found it open. The program says that it is the owner (`new net.Socket({ fd })`).
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(super) fn set(s: Borrowed<'_>, level: c_int, name: c_int, value: c_int) -> Result<()> {
    let to = (&raw const value).cast::<c_void>();
    // SAFETY: `value` lives for the call, and the size is its own.
    let r = unsafe { clib::setsockopt(s.as_raw_fd(), level, name, to, small::<c_int>()) };
    check(r).map(|_| ())
}

pub(super) fn get(s: Borrowed<'_>, level: c_int, name: c_int) -> Result<c_int> {
    let mut value: c_int = 0;
    let mut len = small::<c_int>();
    let to = (&raw mut value).cast::<c_void>();
    // SAFETY: `value` and `len` live for the call, and `len` is the size of `value`.
    check(unsafe { clib::getsockopt(s.as_raw_fd(), level, name, to, &raw mut len) })?;
    Ok(value)
}

/// An address as the system takes it, and its size.
pub(super) struct Raw(pub(super) sockaddr_storage, pub(super) socklen_t);

impl Raw {
    pub(super) fn of(addr: &SocketAddr) -> Raw {
        // SAFETY: the struct is plain numbers, and 0 is a value of each.
        let mut to: sockaddr_storage = unsafe { zeroed() };
        let at = (&raw mut to).cast::<c_void>();
        let len = match addr {
            SocketAddr::V4(a) => {
                // SAFETY: as above.
                let mut v: sockaddr_in = unsafe { zeroed() };
                v.sin_family = libc::AF_INET as libc::sa_family_t;
                v.sin_port = a.port().to_be();
                v.sin_addr.s_addr = u32::from_ne_bytes(a.ip().octets());
                // SAFETY: a storage has room for each address, and is aligned for it.
                unsafe { at.cast::<sockaddr_in>().write(v) };
                small::<sockaddr_in>()
            }
            SocketAddr::V6(a) => {
                // SAFETY: as above.
                let mut v: sockaddr_in6 = unsafe { zeroed() };
                v.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                v.sin6_port = a.port().to_be();
                v.sin6_flowinfo = a.flowinfo();
                v.sin6_addr.s6_addr = a.ip().octets();
                v.sin6_scope_id = a.scope_id();
                // SAFETY: as above.
                unsafe { at.cast::<sockaddr_in6>().write(v) };
                small::<sockaddr_in6>()
            }
        };
        // (macOS has the size in the address too, and reads it there for the source of a group)
        #[cfg(target_os = "macos")]
        {
            to.ss_len = len as u8;
        }
        Raw(to, len)
    }

    pub(super) fn at(&self) -> *const libc::sockaddr {
        (&raw const self.0).cast()
    }
}

pub(super) fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> Result<()> {
    if flags.v6_only && !addr.is_ipv6() {
        return Err(invalid());
    }
    set(s, libc::SOL_SOCKET, libc::SO_REUSEADDR, 1)?;
    if flags.reuse_port {
        // (on macOS the newest socket gets all connections: libuv refuses it there)
        if !cfg!(target_os = "linux") {
            return Err(Error::from_raw_os_error(libc::ENOTSUP));
        }
        set(s, libc::SOL_SOCKET, libc::SO_REUSEPORT, 1)?;
    }
    if addr.is_ipv6() {
        let only = c_int::from(flags.v6_only);
        set(s, libc::IPPROTO_IPV6, libc::IPV6_V6ONLY, only)?;
    }
    let to = Raw::of(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    match check(unsafe { clib::bind(s.as_raw_fd(), to.at(), to.1) }) {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => Err(invalid()),
        Err(e) => Err(e),
    }
}

pub(super) fn listen(s: Borrowed<'_>, backlog: i32) -> Result<()> {
    // SAFETY: the call takes numbers only.
    check(unsafe { clib::listen(s.as_raw_fd(), backlog) }).map(|_| ())
}

fn connect_to(s: Borrowed<'_>, to: *const libc::sockaddr, len: socklen_t) -> Result<bool> {
    loop {
        // SAFETY: the 2 callers give an address of `len` bytes that lives for the call.
        match check(unsafe { clib::connect(s.as_raw_fd(), to, len) }) {
            Ok(_) => return Ok(true),
            Err(e) if e.raw_os_error() == Some(libc::EINPROGRESS) => return Ok(false),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

pub(super) fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> Result<bool> {
    let mut addr = *addr;
    // Linux sends the address "any" to this machine; libuv does it for the others.
    if !cfg!(target_os = "linux") && addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    let to = Raw::of(&addr);
    connect_to(s, to.at(), to.1)
}

/// The address of the path `name`, and its size. Linux: a name that starts with a 0 is no file (abstract).
fn path_addr(name: &[u8]) -> Result<(sockaddr_un, socklen_t)> {
    // SAFETY: the struct is plain numbers, and 0 is a value of each.
    let mut to: sockaddr_un = unsafe { zeroed() };
    to.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let not_a_file = cfg!(target_os = "linux") && name.first() == Some(&0);
    let nul = name.iter().skip(usize::from(not_a_file)).any(|b| *b == 0);
    if name.is_empty() || name.len() > to.sun_path.len() || nul {
        return Err(invalid());
    }
    for (to, from) in to.sun_path.iter_mut().zip(name) {
        // (a `c_char` is signed on some systems)
        *to = from.cast_signed() as libc::c_char;
    }
    let len = if not_a_file {
        offset_of!(sockaddr_un, sun_path) + name.len()
    } else {
        size_of::<sockaddr_un>()
    };
    Ok((to, len as socklen_t))
}

/// Binds the local socket `s` to the path `name`.
pub fn bind_path(s: Borrowed<'_>, name: &[u8]) -> Result<()> {
    let (to, len) = path_addr(name)?;
    // SAFETY: `to` lives for the call, and `len` is not larger than it.
    match check(unsafe { clib::bind(s.as_raw_fd(), (&raw const to).cast(), len) }) {
        Ok(_) => Ok(()),
        // (libuv: as on Windows)
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
            Err(Error::from_raw_os_error(libc::EACCES))
        }
        Err(e) => Err(e),
    }
}

/// Connects the local socket `s` to the path `name`; the value is that of [`super::connect`].
pub fn connect_path(s: Borrowed<'_>, name: &[u8]) -> Result<bool> {
    let (to, len) = path_addr(name)?;
    connect_to(s, (&raw const to).cast(), len)
}

/// The mode of the bound path `name`: all users read, or write, or both, and nothing else (`uv_pipe_chmod`).
pub fn set_path_mode(name: &[u8], read: bool, write: bool) -> Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(name));
    match (read, write) {
        (false, false) => Ok(()),
        (true, false) => crate::files::chmod(path, 0o444),
        (false, true) => crate::files::chmod(path, 0o222),
        (true, true) => crate::files::chmod(path, 0o666),
    }
}

pub(super) fn take_error(s: Borrowed<'_>) -> Result<Option<Error>> {
    let e = get(s, libc::SOL_SOCKET, libc::SO_ERROR)?;
    Ok((e != 0).then(|| Error::from_raw_os_error(e)))
}

pub(super) fn has_pending(s: Borrowed<'_>) -> bool {
    let mut byte = 0_u8;
    let to = (&raw mut byte).cast::<c_void>();
    let flags = libc::MSG_PEEK | libc::MSG_DONTWAIT;
    loop {
        // SAFETY: `byte` lives for the call and has room for the one byte.
        if unsafe { clib::recv(s.as_raw_fd(), to, 1, flags) } >= 0 {
            return true;
        }
        match Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => {}
            Some(e) => {
                let is_quiet = Error::from_raw_os_error(e).kind() == ErrorKind::WouldBlock;
                return !is_quiet && e != libc::ENOTCONN;
            }
            None => return false,
        }
    }
}

pub(super) fn write_now(s: Borrowed<'_>, parts: &[IoSlice<'_>]) -> Result<usize> {
    /// The most parts that one call takes on each system.
    const MOST: usize = 1024;
    let parts = parts.get(..MOST).unwrap_or(parts);
    loop {
        let n = match parts {
            // SAFETY: the bytes live for the call. (The process ignores SIGPIPE: std sets it at the start.)
            [one] => unsafe { libc::write(s.as_raw_fd(), one.as_ptr().cast(), one.len()) },
            // SAFETY: an IoSlice is an iovec (std says so), and the list lives for the call.
            all => unsafe { libc::writev(s.as_raw_fd(), all.as_ptr().cast(), all.len() as c_int) },
        };
        match usize::try_from(n) {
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

pub(super) fn shutdown_write(s: Borrowed<'_>) -> Result<()> {
    // SAFETY: the call takes numbers only.
    check(unsafe { libc::shutdown(s.as_raw_fd(), libc::SHUT_WR) }).map(|_| ())
}

pub(super) fn reset_on_close(s: Borrowed<'_>) -> Result<()> {
    let how = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    let to = (&raw const how).cast::<c_void>();
    let len = small::<libc::linger>();
    // SAFETY: `how` lives for the call, and the size is its own.
    let r = unsafe { clib::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, to, len) };
    match check(r) {
        // (macOS: the peer has closed the connection already)
        Err(e) if e.raw_os_error() != Some(libc::EINVAL) => Err(e),
        _ => Ok(()),
    }
}

pub(super) fn set_no_delay(s: Borrowed<'_>, on: bool) -> Result<()> {
    set(s, libc::IPPROTO_TCP, libc::TCP_NODELAY, c_int::from(on))
}

pub(super) fn set_keep_alive(s: Borrowed<'_>, how: Option<KeepAlive>) -> Result<()> {
    #[cfg(target_os = "macos")]
    const DELAY: c_int = libc::TCP_KEEPALIVE;
    #[cfg(not(target_os = "macos"))]
    const DELAY: c_int = libc::TCP_KEEPIDLE;
    let on = c_int::from(how.is_some());
    set(s, libc::SOL_SOCKET, libc::SO_KEEPALIVE, on)?;
    let Some(KeepAlive {
        delay,
        interval,
        count,
    }) = how
    else {
        return Ok(());
    };
    if delay == 0 || interval == 0 || count == 0 {
        return Err(invalid());
    }
    for (name, value) in [
        (DELAY, delay),
        (libc::TCP_KEEPINTVL, interval),
        (libc::TCP_KEEPCNT, count),
    ] {
        set(s, libc::IPPROTO_TCP, name, value.cast_signed())?;
    }
    Ok(())
}

fn service_option(v6: bool) -> (c_int, c_int) {
    if v6 {
        (libc::IPPROTO_IPV6, libc::IPV6_TCLASS)
    } else {
        (libc::IPPROTO_IP, libc::IP_TOS)
    }
}

pub(super) fn type_of_service(s: Borrowed<'_>, v6: bool) -> Result<i32> {
    let (level, name) = service_option(v6);
    get(s, level, name)
}

pub(super) fn set_type_of_service(s: Borrowed<'_>, v6: bool, value: i32) -> Result<()> {
    let (level, name) = service_option(v6);
    set(s, level, name, value)
}

/// The name of the network interface with the number `index` (`en0`).
pub fn interface_name(index: u32) -> Option<String> {
    let mut name = [0; libc::IF_NAMESIZE];
    // SAFETY: the call writes at most IF_NAMESIZE bytes to `name`, with a 0 at the end.
    let p = unsafe { clib::if_indextoname(index, name.as_mut_ptr()) };
    if p.is_null() {
        return None;
    }
    // SAFETY: the call did not fail, so there is a C string in `name`.
    let name = unsafe { CStr::from_ptr(name.as_ptr()) };
    Some(name.to_string_lossy().into_owned())
}

/// The number of the network interface `name`; 0: there is none.
pub fn interface_index(name: &str) -> u32 {
    let Ok(name) = CString::new(name) else {
        return 0;
    };
    // SAFETY: `name` is a C string that lives for the call.
    unsafe { clib::if_nametoindex(name.as_ptr()) }
}

/// The error of the number that `getaddrinfo` or `getnameinfo` gave (`uv__getaddrinfo_translate_error`).
fn name_error(r: c_int) -> NameError {
    #[cfg(target_os = "macos")]
    match r {
        1 => return NameError::Code("EAI_ADDRFAMILY"),
        7 => return NameError::Code("EAI_NODATA"),
        12 => return NameError::Code("EAI_BADHINTS"),
        13 => return NameError::Code("EAI_PROTOCOL"),
        _ => {}
    }
    #[cfg(target_os = "linux")]
    match r {
        -9 => return NameError::Code("EAI_ADDRFAMILY"),
        -5 => return NameError::Code("EAI_NODATA"),
        _ => {}
    }
    NameError::Code(match r {
        libc::EAI_AGAIN => "EAI_AGAIN",
        libc::EAI_BADFLAGS => "EAI_BADFLAGS",
        libc::EAI_FAIL => "EAI_FAIL",
        libc::EAI_FAMILY => "EAI_FAMILY",
        libc::EAI_MEMORY => "EAI_MEMORY",
        libc::EAI_NONAME => "EAI_NONAME",
        libc::EAI_OVERFLOW => "EAI_OVERFLOW",
        libc::EAI_SERVICE => "EAI_SERVICE",
        libc::EAI_SOCKTYPE => "EAI_SOCKTYPE",
        libc::EAI_SYSTEM => return NameError::Io(Error::last_os_error()),
        _ => "EAI_FAIL",
    })
}

pub(super) fn lookup(
    name: &str,
    family: Family,
    flags: i32,
) -> std::result::Result<Vec<IpAddr>, NameError> {
    let name = CString::new(name).map_err(|_| NameError::Io(invalid()))?;
    // SAFETY: the struct is numbers and pointers, and 0 is a value of each.
    let mut hints: libc::addrinfo = unsafe { zeroed() };
    hints.ai_family = match family {
        Family::Any => libc::AF_UNSPEC,
        Family::V4 => libc::AF_INET,
        Family::V6 => libc::AF_INET6,
    };
    hints.ai_socktype = libc::SOCK_STREAM;
    hints.ai_flags = flags;
    let mut list: *mut libc::addrinfo = null_mut();
    // SAFETY: the name, the hints and the place of the answer live for the call.
    let r = unsafe { clib::getaddrinfo(name.as_ptr(), null(), &raw const hints, &raw mut list) };
    if r != 0 {
        return Err(name_error(r));
    }
    let mut all = Vec::new();
    let mut at = list;
    // SAFETY: the call did not fail, so `list` is a list whose items live until `freeaddrinfo`; an item of a
    // family has an address of that family.
    while let Some(item) = unsafe { at.as_ref() } {
        match item.ai_family {
            libc::AF_INET if !item.ai_addr.is_null() => {
                // SAFETY: as above. (read_unaligned: it asks nothing of the place.)
                let a = unsafe { item.ai_addr.cast::<sockaddr_in>().read_unaligned() };
                all.push(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes()).into());
            }
            libc::AF_INET6 if !item.ai_addr.is_null() => {
                // SAFETY: as above.
                let a = unsafe { item.ai_addr.cast::<sockaddr_in6>().read_unaligned() };
                all.push(Ipv6Addr::from(a.sin6_addr.s6_addr).into());
            }
            _ => {}
        }
        at = item.ai_next;
    }
    if !list.is_null() {
        // SAFETY: the list of the call before, freed once; nothing points into it any more.
        unsafe { clib::freeaddrinfo(list) };
    }
    Ok(all)
}

pub(super) fn name_of(addr: &SocketAddr) -> std::result::Result<(String, String), NameError> {
    /// NI_MAXHOST and NI_MAXSERV.
    const HOST: usize = 1025;
    const SERVICE: usize = 32;
    let from = Raw::of(addr);
    let mut host = MaybeUninit::<[libc::c_char; HOST]>::zeroed();
    let mut service = MaybeUninit::<[libc::c_char; SERVICE]>::zeroed();
    // SAFETY: the address lives for the call and has the size that the call gets; so do the 2 places, which
    // the call fills with C strings.
    let r = unsafe {
        clib::getnameinfo(
            from.at(),
            from.1,
            host.as_mut_ptr().cast(),
            HOST as socklen_t,
            service.as_mut_ptr().cast(),
            SERVICE as socklen_t,
            libc::NI_NAMEREQD,
        )
    };
    if r != 0 {
        return Err(name_error(r));
    }
    // SAFETY: the call did not fail, so both have a C string.
    let text = |p: *const libc::c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    Ok((text(host.as_ptr().cast()), text(service.as_ptr().cast())))
}
