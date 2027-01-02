//! [`super`] on Windows. Each unsafe block is a call of WinSock with memory that this function owns or borrows for
//! the call.

use std::io::{Error, ErrorKind, Result};
use std::mem::{size_of, zeroed};
use std::os::windows::io::{
    AsRawHandle as _, AsRawSocket as _, AsSocket as _, BorrowedSocket, FromRawSocket as _,
    OwnedHandle, OwnedSocket,
};
use std::ptr::null_mut;
use std::sync::Arc;

use windows_sys::Win32::Foundation::{
    ERROR_CONNECTION_ABORTED, ERROR_IO_PENDING, ERROR_NETNAME_DELETED, ERROR_OPERATION_ABORTED,
    HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, FIONBIO, FROM_PROTOCOL_INFO, INVALID_SOCKET, LPFN_ACCEPTEX,
    SIO_GET_EXTENSION_FUNCTION_POINTER, SO_PROTOCOL_INFOW, SO_UPDATE_ACCEPT_CONTEXT, SOCK_DGRAM,
    SOCK_STREAM, SOCKADDR_STORAGE, SOCKET, SOL_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT,
    WSA_FLAG_OVERLAPPED, WSADuplicateSocketW, WSAECONNABORTED, WSAECONNRESET, WSAEINVAL,
    WSAEOPNOTSUPP, WSAGetLastError, WSAGetOverlappedResult, WSAID_ACCEPTEX, WSAIoctl,
    WSAPROTOCOL_INFOW, WSASocketW, getsockopt, ioctlsocket, setsockopt,
};
use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED};
use windows_sys::Win32::System::Threading::{INFINITE, ResetEvent, WaitForMultipleObjects};
use windows_sys::core::GUID;

use super::Kind;

/// The size of the text of [`describe`]: a `WSAPROTOCOL_INFOW`.
pub const DESCRIPTION: usize = size_of::<WSAPROTOCOL_INFOW>();

fn last() -> Error {
    // SAFETY: the call has no arguments.
    Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

/// The text with which the process `pid` opens the socket `s` too. The socket lives until both have closed it; so this
/// process keeps it open until the other one has it.
pub fn describe(s: BorrowedSocket<'_>, pid: u32) -> Result<Vec<u8>> {
    // SAFETY: the struct is numbers and a text, and 0 is a value of each.
    let mut info: WSAPROTOCOL_INFOW = unsafe { zeroed() };
    // SAFETY: the socket is open, and `info` lives for the call.
    if unsafe { WSADuplicateSocketW(s.as_raw_socket() as SOCKET, pid, &raw mut info) } != 0 {
        return Err(last());
    }
    // SAFETY: the struct has no byte that is not set: it was zeros, and its fields have no room between them.
    let bytes = unsafe { std::slice::from_raw_parts((&raw const info).cast::<u8>(), DESCRIPTION) };
    Ok(bytes.to_vec())
}

/// The socket of a [`describe`] for this process: it never blocks, and no child gets it.
pub fn open(text: &[u8]) -> Result<OwnedSocket> {
    if text.len() != DESCRIPTION {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    // SAFETY: the text has the size of the struct, which is numbers only: each value is one.
    let info = unsafe { text.as_ptr().cast::<WSAPROTOCOL_INFOW>().read_unaligned() };
    let flags = WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT;
    let any = FROM_PROTOCOL_INFO;
    // (a process can get its first socket here)
    super::super::sys::start();
    // SAFETY: `info` lives for the call.
    let s = unsafe { WSASocketW(any, any, any, &raw const info, 0, flags) };
    if s == INVALID_SOCKET {
        return Err(last());
    }
    // SAFETY: the socket is new, and nobody else has it.
    let owned = unsafe { OwnedSocket::from_raw_socket(s as u64) };
    let mut on = 1u32;
    // SAFETY: `on` lives for the call.
    match unsafe { ioctlsocket(s, FIONBIO, &raw mut on) } {
        0 => Ok(owned),
        _ => Err(last()),
    }
}

/// What the socket `s` is.
pub fn kind_of(s: BorrowedSocket<'_>) -> Kind {
    // SAFETY: as in `describe`.
    let mut info: WSAPROTOCOL_INFOW = unsafe { zeroed() };
    let mut len = DESCRIPTION as i32;
    let to = (&raw mut info).cast::<u8>();
    let s = s.as_raw_socket() as SOCKET;
    // SAFETY: `info` and `len` live for the call, and `len` is the size of `info`.
    if unsafe { getsockopt(s, SOL_SOCKET, SO_PROTOCOL_INFOW, to, &raw mut len) } != 0 {
        return Kind::Other;
    }
    let inet = [i32::from(AF_INET), i32::from(AF_INET6)].contains(&info.iAddressFamily);
    match info.iSocketType {
        SOCK_STREAM if inet => Kind::Tcp,
        SOCK_DGRAM if inet => Kind::Udp,
        _ => Kind::Other,
    }
}

fn map_accept_error(err: Error) -> Error {
    match err.raw_os_error().map(i32::cast_unsigned) {
        Some(ERROR_NETNAME_DELETED | ERROR_CONNECTION_ABORTED) => {
            ErrorKind::ConnectionAborted.into()
        }
        _ => match err.raw_os_error() {
            Some(WSAECONNRESET | WSAECONNABORTED) => ErrorKind::ConnectionAborted.into(),
            _ => err,
        },
    }
}

/// Overlapped `AcceptEx` on a TCP listening socket shared across processes.
///
/// Windows `accept()` (`mswsock!WSPAccept`) can block inside the kernel even with `FIONBIO = 1`
/// when two processes sharing a `WSADuplicateSocketW` listener race on a single incoming
/// connection. Overlapped `AcceptEx` cancels cleanly via `CancelIoEx` when `bell` rings
/// (matching libuv's `uv_tcp_queue_accept`).
pub struct Acceptor {
    listen: Arc<OwnedSocket>,
    accept_ex: LPFN_ACCEPTEX,
    v6: bool,
    event: OwnedHandle,
}

impl Acceptor {
    /// Loads `AcceptEx` for `listen`, which must be a listening IPv4 or IPv6 TCP socket.
    pub fn new(listen: Arc<OwnedSocket>) -> Result<Acceptor> {
        // SAFETY: as in `describe`.
        let mut info: WSAPROTOCOL_INFOW = unsafe { zeroed() };
        let mut len = DESCRIPTION as i32;
        let raw_listen = listen.as_raw_socket() as SOCKET;
        // SAFETY: `info` and `len` live for the call, and `len` is the size of `info`.
        if unsafe {
            getsockopt(
                raw_listen,
                SOL_SOCKET,
                SO_PROTOCOL_INFOW,
                (&raw mut info).cast::<u8>(),
                &raw mut len,
            )
        } != 0
        {
            return Err(last());
        }
        let v6 = if info.iAddressFamily == i32::from(AF_INET6) {
            true
        } else if info.iAddressFamily == i32::from(AF_INET) {
            false
        } else {
            return Err(Error::from_raw_os_error(WSAEINVAL));
        };
        let mut guid = WSAID_ACCEPTEX;
        let mut accept_ex: LPFN_ACCEPTEX = None;
        let mut bytes = 0u32;
        // SAFETY: `guid`, `accept_ex`, and `bytes` live for the call with matching byte lengths.
        let r = unsafe {
            WSAIoctl(
                raw_listen,
                SIO_GET_EXTENSION_FUNCTION_POINTER,
                (&raw mut guid).cast(),
                size_of::<GUID>() as u32,
                (&raw mut accept_ex).cast(),
                size_of::<LPFN_ACCEPTEX>() as u32,
                &raw mut bytes,
                null_mut(),
                None,
            )
        };
        if r != 0 {
            return Err(last());
        }
        if accept_ex.is_none() {
            return Err(Error::from_raw_os_error(WSAEOPNOTSUPP));
        }
        let event = crate::pipe::event()?;
        Ok(Acceptor {
            listen,
            accept_ex,
            v6,
            event,
        })
    }

    /// Accepts one connection using overlapped `AcceptEx`, or returns `Ok(None)` when `bell` rings.
    pub fn accept(&mut self, bell: &crate::pipe::Bell) -> Result<Option<OwnedSocket>> {
        const ADDR_LEN: usize = size_of::<SOCKADDR_STORAGE>() + 16;
        let Some(accept_ex) = self.accept_ex else {
            return Err(Error::from_raw_os_error(WSAEOPNOTSUPP));
        };
        let accept_sock = super::super::sys::tcp(self.v6)?;
        let raw_listen = self.listen.as_raw_socket() as SOCKET;
        let raw_accept = accept_sock.as_raw_socket() as SOCKET;
        let ev = self.event.as_raw_handle();
        // SAFETY: `ev` is an open manual-reset event owned by `self`.
        unsafe { ResetEvent(ev) };
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..OVERLAPPED::default()
        };
        let mut buf = [0u8; ADDR_LEN * 2];
        let mut received = 0u32;
        // SAFETY: `raw_listen` and `raw_accept` stay open; `buf`, `received`, and `ov` live until
        // either synchronous completion or `WSAGetOverlappedResult(..., 1)` returns.
        let done = unsafe {
            accept_ex(
                raw_listen,
                raw_accept,
                buf.as_mut_ptr().cast(),
                0,
                ADDR_LEN as u32,
                ADDR_LEN as u32,
                &raw mut received,
                &raw mut ov,
            )
        };
        if done == 0 {
            let err = last();
            if err.raw_os_error() != Some(ERROR_IO_PENDING.cast_signed()) {
                return Err(map_accept_error(err));
            }
            let both = [ev, bell.raw()];
            // SAFETY: both handles stay open for the call, and `both` has 2 entries.
            let wait = unsafe { WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE) };
            let wait_err = (wait == WAIT_FAILED).then(Error::last_os_error);
            let cancelled = wait != WAIT_OBJECT_0;
            if cancelled {
                // SAFETY: `raw_listen` is open and `ov` is this thread's pending overlapped call.
                unsafe { CancelIoEx(raw_listen as HANDLE, &raw const ov) };
            }
            let mut transferred = 0u32;
            let mut flags = 0u32;
            // SAFETY: waits until the kernel releases `ov` and `buf` (completed or cancelled).
            let ok = unsafe {
                WSAGetOverlappedResult(
                    raw_listen,
                    &raw const ov,
                    &raw mut transferred,
                    1,
                    &raw mut flags,
                )
            };
            if cancelled {
                if ok != 0 {
                    let _ = super::super::sys::reset_on_close(accept_sock.as_socket());
                }
                return match wait_err {
                    Some(e) => Err(e),
                    None => Ok(None),
                };
            }
            if ok == 0 {
                let err = last();
                if err.raw_os_error() == Some(ERROR_OPERATION_ABORTED.cast_signed()) {
                    return Ok(None);
                }
                return Err(map_accept_error(err));
            }
        }
        // SAFETY: `raw_accept` is open, `raw_listen` lives for the call, and its size matches.
        if unsafe {
            setsockopt(
                raw_accept,
                SOL_SOCKET,
                SO_UPDATE_ACCEPT_CONTEXT,
                (&raw const raw_listen).cast::<u8>(),
                size_of::<SOCKET>() as i32,
            )
        } != 0
        {
            return Err(map_accept_error(last()));
        }
        let mut on = 1u32;
        // SAFETY: `on` lives for the call.
        if unsafe { ioctlsocket(raw_accept, FIONBIO, &raw mut on) } != 0 {
            return Err(last());
        }
        Ok(Some(accept_sock))
    }
}
