//! [`super`] on Windows. Each unsafe block is a call of WinSock with memory that this function owns or
//! borrows for the call.

use std::io::{Error, IoSlice, Result};
use std::mem::{size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::windows::io::{
    AsRawHandle as _, AsRawSocket as _, BorrowedHandle, FromRawSocket as _, OwnedSocket,
};
use std::ptr::{null, null_mut};
use std::sync::Once;

use windows_sys::Win32::Networking::WinSock::{
    ADDRINFOW, AF_INET, AF_INET6, AF_UNSPEC, FIONBIO, FreeAddrInfoW, GetAddrInfoW, GetNameInfoW,
    INVALID_SOCKET, IP_TOS, IPPROTO_IP, IPPROTO_IPV6, IPPROTO_TCP, IPV6_TCLASS, IPV6_V6ONLY,
    LINGER, MSG_PEEK, NI_NAMEREQD, SD_SEND, SIO_TCP_INITIAL_RTO, SO_ERROR, SO_KEEPALIVE, SO_LINGER,
    SOCK_STREAM, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_STORAGE, SOCKET, SOL_SOCKET,
    TCP_INITIAL_RTO_PARAMETERS, TCP_KEEPCNT, TCP_KEEPIDLE, TCP_KEEPINTVL, TCP_NODELAY,
    WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSA_NOT_ENOUGH_MEMORY, WSABUF, WSADATA,
    WSAEAFNOSUPPORT, WSAEINVAL, WSAENOTCONN, WSAENOTSOCK, WSAEOPNOTSUPP, WSAESOCKTNOSUPPORT,
    WSAEWOULDBLOCK, WSAGetLastError, WSAHOST_NOT_FOUND, WSAIoctl, WSANO_DATA, WSANO_RECOVERY,
    WSASend, WSASocketW, WSAStartup, WSATRY_AGAIN, WSATYPE_NOT_FOUND, bind as sys_bind,
    connect as sys_connect, getsockopt, ioctlsocket, listen as sys_listen, recv, setsockopt,
    shutdown,
};
use windows_sys::Win32::System::Pipes::{PIPE_READMODE_BYTE, PIPE_WAIT, SetNamedPipeHandleState};

use super::{BindFlags, Borrowed, Family, KeepAlive, NameError};

pub(super) fn last() -> Error {
    // SAFETY: the call has no arguments.
    Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

pub(super) fn check(r: i32) -> Result<()> {
    if r == 0 { Ok(()) } else { Err(last()) }
}

pub(super) fn raw(s: Borrowed<'_>) -> SOCKET {
    s.as_raw_socket() as SOCKET
}

pub(super) fn small<T>() -> i32 {
    size_of::<T>() as i32
}

/// Is what a client opened by its name the end of a named pipe? The system opens a file, a folder or a device by the
/// same call. An error has node's code: a file is `WSAENOTSOCK`, a device (`NUL`) is `IsADirectory`.
pub fn check_pipe(h: BorrowedHandle<'_>) -> Result<()> {
    // ERROR_INVALID_FUNCTION, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER
    const NO_CALL: i32 = 1;
    const DENIED: i32 = 5;
    const NO_PIPE: i32 = 87;
    let mode = PIPE_READMODE_BYTE | PIPE_WAIT;
    // SAFETY: the handle is open during the call, `mode` lives for it, and null stands for no change.
    let done =
        unsafe { SetNamedPipeHandleState(h.as_raw_handle(), &raw const mode, null(), null()) };
    if done != 0 {
        return Ok(());
    }
    let e = Error::last_os_error();
    match e.raw_os_error() {
        // (a pipe that is open for one way only)
        Some(DENIED) => Ok(()),
        Some(NO_PIPE) => Err(Error::from_raw_os_error(WSAENOTSOCK)),
        Some(NO_CALL) => Err(std::io::ErrorKind::IsADirectory.into()),
        _ => Err(e),
    }
}

/// WinSock starts once in a process; std starts it only with its own first socket.
pub(super) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // SAFETY: the struct is numbers and a pointer, and 0 is a value of each.
        let mut data: WSADATA = unsafe { zeroed() };
        // SAFETY: `data` lives for the call. (An error shows at the first call that needs WinSock.)
        unsafe { WSAStartup(0x202, &raw mut data) };
    });
}

pub(super) fn tcp(v6: bool) -> Result<OwnedSocket> {
    open(v6, SOCK_STREAM, IPPROTO_TCP)
}

/// A new socket of the kind `kind` that never blocks.
pub(super) fn open(v6: bool, kind: i32, protocol: i32) -> Result<OwnedSocket> {
    start();
    let family = i32::from(if v6 { AF_INET6 } else { AF_INET });
    let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
    // SAFETY: the call takes numbers, and null for no protocol info.
    let s = unsafe { WSASocketW(family, kind, protocol, null(), 0, flags) };
    if s == INVALID_SOCKET {
        return Err(last());
    }
    // SAFETY: the socket is new, and nobody else has it.
    let owned = unsafe { OwnedSocket::from_raw_socket(s as u64) };
    let mut on = 1u32;
    // SAFETY: `on` lives for the call.
    check(unsafe { ioctlsocket(s, FIONBIO, &raw mut on) })?;
    Ok(owned)
}

pub(super) fn set(s: Borrowed<'_>, level: i32, name: i32, value: i32) -> Result<()> {
    let to = (&raw const value).cast::<u8>();
    // SAFETY: `value` lives for the call, and the size is its own.
    check(unsafe { setsockopt(raw(s), level, name, to, small::<i32>()) })
}

pub(super) fn get(s: Borrowed<'_>, level: i32, name: i32) -> Result<i32> {
    let (mut value, mut len) = (0i32, small::<i32>());
    let to = (&raw mut value).cast::<u8>();
    // SAFETY: `value` and `len` live for the call, and `len` is the size of `value`.
    check(unsafe { getsockopt(raw(s), level, name, to, &raw mut len) })?;
    Ok(value)
}

/// An address as the system takes it, and its size.
pub(super) struct Raw(pub(super) SOCKADDR_STORAGE, pub(super) i32);

impl Raw {
    pub(super) fn of(addr: &SocketAddr) -> Raw {
        // SAFETY: the struct is plain numbers, and 0 is a value of each.
        let mut to: SOCKADDR_STORAGE = unsafe { zeroed() };
        let at = &raw mut to;
        let len = match addr {
            SocketAddr::V4(a) => {
                // SAFETY: as above.
                let mut v: SOCKADDR_IN = unsafe { zeroed() };
                v.sin_family = AF_INET;
                v.sin_port = a.port().to_be();
                v.sin_addr.S_un.S_addr = u32::from_ne_bytes(a.ip().octets());
                // SAFETY: a storage has room for each address, and is aligned for it.
                unsafe { at.cast::<SOCKADDR_IN>().write(v) };
                small::<SOCKADDR_IN>()
            }
            SocketAddr::V6(a) => {
                // SAFETY: as above.
                let mut v: SOCKADDR_IN6 = unsafe { zeroed() };
                v.sin6_family = AF_INET6;
                v.sin6_port = a.port().to_be();
                v.sin6_flowinfo = a.flowinfo();
                v.sin6_addr.u.Byte = a.ip().octets();
                v.Anonymous.sin6_scope_id = a.scope_id();
                // SAFETY: as above.
                unsafe { at.cast::<SOCKADDR_IN6>().write(v) };
                small::<SOCKADDR_IN6>()
            }
        };
        Raw(to, len)
    }

    pub(super) fn at(&self) -> *const SOCKADDR {
        (&raw const self.0).cast()
    }
}

pub(super) fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> Result<()> {
    if flags.v6_only && !addr.is_ipv6() {
        return Err(Error::from_raw_os_error(WSAEINVAL));
    }
    if flags.reuse_port {
        return Err(Error::from_raw_os_error(WSAEOPNOTSUPP));
    }
    if addr.is_ipv6() {
        // (libuv goes on with an error: the address still works)
        let _ = set(s, IPPROTO_IPV6, IPV6_V6ONLY, i32::from(flags.v6_only));
    }
    let to = Raw::of(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    check(unsafe { sys_bind(raw(s), to.at(), to.1) })
}

pub(super) fn listen(s: Borrowed<'_>, backlog: i32) -> Result<()> {
    // SAFETY: the call takes numbers only.
    check(unsafe { sys_listen(raw(s), backlog) })
}

pub(super) fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> Result<bool> {
    let mut addr = *addr;
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    if addr.ip().is_loopback() {
        // This machine answers at once, so a port with no listener is known after the first try. Without
        // this Windows tries for 2 seconds. (An old Windows knows the option not: then it waits.)
        let once = TCP_INITIAL_RTO_PARAMETERS {
            Rtt: u16::MAX,
            MaxSynRetransmissions: u8::MAX - 1,
        };
        let mut n = 0u32;
        // SAFETY: `once` and `n` live for the call, and the size is that of `once`.
        unsafe {
            WSAIoctl(
                raw(s),
                SIO_TCP_INITIAL_RTO,
                (&raw const once).cast(),
                size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
                null_mut(),
                0,
                &raw mut n,
                null_mut(),
                None,
            )
        };
    }
    let to = Raw::of(&addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    match check(unsafe { sys_connect(raw(s), to.at(), to.1) }) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(WSAEWOULDBLOCK) => Ok(false),
        Err(e) => Err(e),
    }
}

pub(super) fn take_error(s: Borrowed<'_>) -> Result<Option<Error>> {
    let e = get(s, SOL_SOCKET, SO_ERROR)?;
    Ok((e != 0).then(|| Error::from_raw_os_error(e)))
}

pub(super) fn has_pending(s: Borrowed<'_>) -> bool {
    let mut byte = 0_u8;
    // SAFETY: `byte` lives for the call and has room for the one byte. The socket never blocks.
    if unsafe { recv(raw(s), &raw mut byte, 1, MSG_PEEK) } >= 0 {
        return true;
    }
    !matches!(
        last().raw_os_error(),
        Some(WSAEWOULDBLOCK | WSAENOTCONN | WSAENOTSOCK) | None
    )
}

pub(super) fn write_now(s: Borrowed<'_>, parts: &[IoSlice<'_>]) -> Result<usize> {
    let count = u32::try_from(parts.len()).unwrap_or(u32::MAX);
    let mut n = 0u32;
    // SAFETY: an IoSlice is a WSABUF (std says so); the list and its bytes live for the call, which only
    // reads them. No OVERLAPPED: the call ends with what the socket took.
    check(unsafe {
        WSASend(
            raw(s),
            parts.as_ptr().cast::<WSABUF>(),
            count,
            &raw mut n,
            0,
            null_mut(),
            None,
        )
    })?;
    Ok(n as usize)
}

pub(super) fn shutdown_write(s: Borrowed<'_>) -> Result<()> {
    // SAFETY: the call takes numbers only.
    check(unsafe { shutdown(raw(s), SD_SEND) })
}

pub(super) fn reset_on_close(s: Borrowed<'_>) -> Result<()> {
    let how = LINGER {
        l_onoff: 1,
        l_linger: 0,
    };
    let to = (&raw const how).cast::<u8>();
    // SAFETY: `how` lives for the call, and the size is its own.
    check(unsafe { setsockopt(raw(s), SOL_SOCKET, SO_LINGER, to, small::<LINGER>()) })
}

pub(super) fn set_no_delay(s: Borrowed<'_>, on: bool) -> Result<()> {
    set(s, IPPROTO_TCP, TCP_NODELAY, i32::from(on))
}

pub(super) fn set_keep_alive(s: Borrowed<'_>, how: Option<KeepAlive>) -> Result<()> {
    set(s, SOL_SOCKET, SO_KEEPALIVE, i32::from(how.is_some()))?;
    let Some(KeepAlive {
        delay,
        interval,
        count,
    }) = how
    else {
        return Ok(());
    };
    if delay == 0 || interval == 0 || count == 0 {
        return Err(Error::from_raw_os_error(WSAEINVAL));
    }
    for (name, value) in [
        (TCP_KEEPIDLE, delay),
        (TCP_KEEPINTVL, interval),
        (TCP_KEEPCNT, count),
    ] {
        set(s, IPPROTO_TCP, name, value.cast_signed())?;
    }
    Ok(())
}

fn service_option(v6: bool) -> (i32, i32) {
    if v6 {
        (IPPROTO_IPV6, IPV6_TCLASS)
    } else {
        (IPPROTO_IP, IP_TOS)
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

/// `uv__getaddrinfo_translate_error`.
fn name_error(r: i32) -> NameError {
    NameError::Code(match r {
        WSATRY_AGAIN => "EAI_AGAIN",
        WSAEINVAL => "EAI_BADFLAGS",
        WSANO_RECOVERY => "EAI_FAIL",
        WSAEAFNOSUPPORT => "EAI_FAMILY",
        WSA_NOT_ENOUGH_MEMORY => "EAI_MEMORY",
        WSAHOST_NOT_FOUND => "EAI_NONAME",
        WSATYPE_NOT_FOUND => "EAI_SERVICE",
        WSAESOCKTNOSUPPORT => "EAI_SOCKTYPE",
        WSANO_DATA => "EAI_NODATA",
        r => return NameError::Io(Error::from_raw_os_error(r)),
    })
}

pub(super) fn lookup(
    name: &str,
    family: Family,
    flags: i32,
) -> std::result::Result<Vec<IpAddr>, NameError> {
    start();
    if name.contains('\0') {
        return Err(NameError::Io(Error::from_raw_os_error(WSAEINVAL)));
    }
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the struct is numbers and pointers, and 0 is a value of each.
    let mut hints: ADDRINFOW = unsafe { zeroed() };
    hints.ai_family = i32::from(match family {
        Family::Any => AF_UNSPEC,
        Family::V4 => AF_INET,
        Family::V6 => AF_INET6,
    });
    hints.ai_socktype = SOCK_STREAM;
    hints.ai_flags = flags;
    let mut list: *mut ADDRINFOW = null_mut();
    // SAFETY: the name (with its 0), the hints and the place of the answer live for the call.
    let r = unsafe { GetAddrInfoW(name.as_ptr(), null(), &raw const hints, &raw mut list) };
    if r != 0 {
        return Err(name_error(r));
    }
    let mut all = Vec::new();
    let mut at = list;
    // SAFETY: the call did not fail, so `list` is a list whose items live until `FreeAddrInfoW`; an item of a
    // family has an address of that family.
    while let Some(item) = unsafe { at.as_ref() } {
        if !item.ai_addr.is_null() && item.ai_family == i32::from(AF_INET) {
            // SAFETY: as above; each view of an IN_ADDR is numbers.
            let a = unsafe {
                item.ai_addr
                    .cast::<SOCKADDR_IN>()
                    .read_unaligned()
                    .sin_addr
                    .S_un
                    .S_addr
            };
            all.push(Ipv4Addr::from(a.to_ne_bytes()).into());
        } else if !item.ai_addr.is_null() && item.ai_family == i32::from(AF_INET6) {
            // SAFETY: as above.
            let a = unsafe {
                item.ai_addr
                    .cast::<SOCKADDR_IN6>()
                    .read_unaligned()
                    .sin6_addr
                    .u
                    .Byte
            };
            all.push(Ipv6Addr::from(a).into());
        }
        at = item.ai_next;
    }
    if !list.is_null() {
        // SAFETY: the list of the call before, freed once; nothing points into it any more.
        unsafe { FreeAddrInfoW(list) };
    }
    Ok(all)
}

pub(super) fn name_of(addr: &SocketAddr) -> std::result::Result<(String, String), NameError> {
    start();
    let from = Raw::of(addr);
    let (mut host, mut service) = ([0u16; 1025], [0u16; 32]);
    // SAFETY: the address lives for the call and has the size that the call gets; so do the 2 places.
    let r = unsafe {
        GetNameInfoW(
            from.at(),
            from.1,
            host.as_mut_ptr(),
            host.len() as u32,
            service.as_mut_ptr(),
            service.len() as u32,
            NI_NAMEREQD as i32,
        )
    };
    if r != 0 {
        return Err(name_error(r));
    }
    let text = |t: &[u16]| {
        let end = t.iter().position(|u| *u == 0).unwrap_or(t.len());
        String::from_utf16_lossy(t.get(..end).unwrap_or(t))
    };
    Ok((text(&host), text(&service)))
}
