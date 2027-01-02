//! Sockets that never block: what `node:net` and `node:dns` need and std does not have (a socket before
//! its bind or connect, a connect that does not wait, a write that asks no reactor first, the options of
//! libuv), and the two calls of the name service, which do wait.
//!
//! ```text
//!  tcp(v6) ─► bind ─► listen             ─► std::net::TcpListener ─► the reactor
//!          └► (bind) ─► connect          ─► std::net::TcpStream   ─► the reactor (its end: writable)
//!  unix()  ─► bind_path ─► listen        (Linux, macOS; Windows has the named pipes of tokio)
//!          └► connect_path
//!  write_now(socket, parts)              what the system takes now
//!  lookup, name_of                       getaddrinfo, getnameinfo: on a thread of their own
//!  udp::*                                the sockets of datagrams
//!  give                                  a socket goes to another process
//! ```
//!
//! The steps and their errors are those of libuv 1.52.1 (`uv__tcp_bind`, `uv__tcp_connect`, `uv_pipe_bind2`,
//! `uv_pipe_connect2`, `uv__tcp_keepalive`).

#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "socket/unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "socket/windows.rs"]
mod sys;

#[path = "socket/give.rs"]
pub mod give;
pub mod udp;

use std::io::{self, IoSlice};
use std::net::{IpAddr, SocketAddr};

#[cfg(unix)]
pub use sys::{
    adopt, bind_path, connect_path, interface_index, interface_name, set_path_mode, stop_blocking,
    unix,
};

#[cfg(windows)]
pub use sys::check_pipe;

/// A socket that nobody else has.
#[cfg(unix)]
pub type Owned = std::os::fd::OwnedFd;
/// A socket that nobody else has.
#[cfg(windows)]
pub type Owned = std::os::windows::io::OwnedSocket;
/// A socket of somebody else, open for the call.
#[cfg(unix)]
pub type Borrowed<'a> = std::os::fd::BorrowedFd<'a>;
/// A socket of somebody else, open for the call.
#[cfg(windows)]
pub type Borrowed<'a> = std::os::windows::io::BorrowedSocket<'a>;

/// A new TCP socket that never blocks. A child process does not get it.
pub fn tcp(v6: bool) -> io::Result<Owned> {
    sys::tcp(v6)
}

/// How [`bind`] binds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BindFlags {
    /// An IPv6 address takes no IPv4 connections.
    pub v6_only: bool,
    /// Other sockets with this flag can have the same port: the system gives each a part of the
    /// connections (Linux; an error of the kind `Unsupported` elsewhere).
    pub reuse_port: bool,
}

/// Binds the TCP socket `s` to `addr`.
pub fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> io::Result<()> {
    sys::bind(s, addr, flags)
}

/// The bound socket `s` takes connections; at most `backlog` wait.
pub fn listen(s: Borrowed<'_>, backlog: i32) -> io::Result<()> {
    sys::listen(s, backlog)
}

/// Starts to connect the TCP socket `s`. True: it is connected. False: it is on its way, and the socket
/// becomes writable at the end ([`take_error`] has the error then).
pub fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> io::Result<bool> {
    sys::connect(s, addr)
}

/// The error that waits at the socket `s`, if there is one.
pub fn take_error(s: Borrowed<'_>) -> io::Result<Option<io::Error>> {
    sys::take_error(s)
}

/// Would a read of the socket `s` give something now: bytes, the end, or an error? Nothing is read.
pub fn has_pending(s: Borrowed<'_>) -> bool {
    sys::has_pending(s)
}

/// Writes what the socket `s` takes now of `parts`, in one call of the system. An error of the kind
/// `WouldBlock`: it takes nothing now.
pub fn write_now(s: Borrowed<'_>, parts: &[IoSlice<'_>]) -> io::Result<usize> {
    sys::write_now(s, parts)
}

/// Ends the write side of the socket `s`: its peer reads the end.
pub fn shutdown_write(s: Borrowed<'_>) -> io::Result<()> {
    sys::shutdown_write(s)
}

/// The close of the socket `s` sends a reset, and what waits is lost.
pub fn reset_on_close(s: Borrowed<'_>) -> io::Result<()> {
    sys::reset_on_close(s)
}

/// TCP_NODELAY.
pub fn set_no_delay(s: Borrowed<'_>, on: bool) -> io::Result<()> {
    sys::set_no_delay(s, on)
}

/// The probes of a connection with no traffic, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeepAlive {
    /// The time before the first probe.
    pub delay: u32,
    /// The time from one probe to the next.
    pub interval: u32,
    /// So many probes with no answer end the connection.
    pub count: u32,
}

/// Turns the probes on, or off with `None`. A 0 in `how` is an error of the kind `InvalidInput`, but the
/// probes are on then, with the times of the system.
pub fn set_keep_alive(s: Borrowed<'_>, how: Option<KeepAlive>) -> io::Result<()> {
    sys::set_keep_alive(s, how)
}

/// The type of service of what the socket `s` sends (the traffic class with `v6`).
pub fn type_of_service(s: Borrowed<'_>, v6: bool) -> io::Result<i32> {
    sys::type_of_service(s, v6)
}

/// Sets [`type_of_service`].
pub fn set_type_of_service(s: Borrowed<'_>, v6: bool, value: i32) -> io::Result<()> {
    sys::set_type_of_service(s, v6, value)
}

/// Why the name service gives nothing.
#[derive(Debug)]
pub enum NameError {
    /// The code of libuv for it (`EAI_NONAME`, ..), with no `UV_`.
    Code(&'static str),
    /// An error of the system.
    Io(io::Error),
}

/// Which addresses [`lookup`] looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Any,
    V4,
    V6,
}

/// The addresses of the host `name`, in the order of the system (`getaddrinfo` for a stream socket).
/// `flags`: the `AI_` numbers of this system. It waits for the name service.
pub fn lookup(name: &str, family: Family, flags: i32) -> Result<Vec<IpAddr>, NameError> {
    sys::lookup(name, family, flags)
}

/// The name of the host with the address `addr`, and the name of the service of its port (`getnameinfo`,
/// which must find a name). It waits for the name service.
pub fn name_of(addr: &SocketAddr) -> Result<(String, String), NameError> {
    sys::name_of(addr)
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    use super::*;

    fn borrowed(s: &Owned) -> Borrowed<'_> {
        #[cfg(unix)]
        return std::os::fd::AsFd::as_fd(s);
        #[cfg(windows)]
        return std::os::windows::io::AsSocket::as_socket(s);
    }

    fn lo(port: u16) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, port).into()
    }

    fn wait<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        for _ in 0..2_000 {
            match f() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                r => return r,
            }
        }
        f()
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_socket_binds_listens_connects_and_writes() {
        let s = tcp(false).unwrap();
        bind(borrowed(&s), &lo(0), BindFlags::default()).unwrap();
        listen(borrowed(&s), 8).unwrap();
        let server = TcpListener::from(s);
        let to = server.local_addr().unwrap();
        // (a second bind of a port in use)
        let other = tcp(false).unwrap();
        let used = bind(borrowed(&other), &to, BindFlags::default())
            .and_then(|()| listen(borrowed(&other), 8));
        assert_eq!(used.unwrap_err().kind(), io::ErrorKind::AddrInUse);

        let c = tcp(false).unwrap();
        connect(borrowed(&c), &to).unwrap();
        let (mut got, _) = wait(|| server.accept()).unwrap();
        got.set_nonblocking(false).unwrap();
        let parts = [IoSlice::new(b"ab"), IoSlice::new(b""), IoSlice::new(b"cde")];
        assert_eq!(wait(|| write_now(borrowed(&c), &parts)).unwrap(), 5);
        assert!(take_error(borrowed(&c)).unwrap().is_none());
        set_no_delay(borrowed(&c), true).unwrap();
        let probes = KeepAlive {
            delay: 5,
            interval: 1,
            count: 10,
        };
        set_keep_alive(borrowed(&c), Some(probes)).unwrap();
        let zero = KeepAlive { delay: 0, ..probes };
        let e = set_keep_alive(borrowed(&c), Some(zero)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        set_keep_alive(borrowed(&c), None).unwrap();
        shutdown_write(borrowed(&c)).unwrap();
        let mut text = String::new();
        got.read_to_string(&mut text).unwrap();
        assert_eq!(text, "abcde");
        let c = TcpStream::from(c);
        assert_eq!(c.peer_addr().unwrap(), to);
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_reset_is_an_error_at_the_peer() {
        let server = TcpListener::bind(lo(0)).unwrap();
        let c = tcp(false).unwrap();
        connect(borrowed(&c), &server.local_addr().unwrap()).unwrap();
        let (mut got, _) = server.accept().unwrap();
        reset_on_close(borrowed(&c)).unwrap();
        drop(c);
        let e = got.read(&mut [0; 8]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn the_name_service_knows_the_host_itself() {
        let all = lookup("localhost", Family::Any, 0).unwrap();
        assert!(all.iter().all(|a| a.is_loopback()) && !all.is_empty());
        let v4 = lookup("localhost", Family::V4, 0).unwrap();
        // (a hosts file may name it twice)
        let is_lo = |a: &IpAddr| *a == IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert!(v4.iter().all(is_lo) && !v4.is_empty(), "{v4:?}");
        // (no name of the DNS is so long, so no server is asked)
        match lookup(&"x".repeat(400), Family::Any, 0) {
            Err(NameError::Code(c)) => assert!(c.starts_with("EAI_"), "{c}"),
            r => panic!("{r:?}"),
        }
        let (_, service) = name_of(&lo(80)).unwrap();
        assert_eq!(service, "http");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_path_is_a_socket_too() {
        let dir = std::env::temp_dir().join(format!("ep9-os-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let name = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
        let s = unix().unwrap();
        bind_path(borrowed(&s), name).unwrap();
        // (no listen yet)
        let early = connect_path(borrowed(&unix().unwrap()), name).unwrap_err();
        assert_eq!(early.kind(), io::ErrorKind::ConnectionRefused);
        listen(borrowed(&s), 4).unwrap();
        set_path_mode(name, true, true).unwrap();
        let c = unix().unwrap();
        assert!(connect_path(borrowed(&c), name).unwrap());
        let server = std::os::unix::net::UnixListener::from(s);
        server.accept().unwrap();
        for bad in [&b""[..], b"a\0b", &[b'x'; 300]] {
            let e = connect_path(borrowed(&c), bad).unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
