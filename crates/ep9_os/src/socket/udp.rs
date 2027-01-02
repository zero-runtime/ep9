//! Sockets of datagrams that never block: what `node:dgram` and the resolvers of `node:dns` need and std does
//! not have (a bind with the flags of libuv, a send of many parts, the end of a connect, the sources of a
//! group).
//!
//! ```text
//!  udp(v6) ─► bind ─► send, receive
//!                └──► connect ─► send with no address, receive ─► disconnect
//!  set_*, join4, join6     the options; an error of the system if the socket is not right for them
//! ```
//!
//! The steps and their errors are those of libuv 1.52.1 (`uv__udp_bind`, `uv__udp_connect`, `uv__udp_sendmsg1`,
//! `uv__udp_recvmsg`, `uv_udp_set_*`).

#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "udp/unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "udp/windows.rs"]
mod sys;

use std::io::{self, IoSlice};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use super::{Borrowed, Owned};

#[cfg(unix)]
pub use sys::adopt;

/// A new UDP socket that never blocks. A child process does not get it.
pub fn udp(v6: bool) -> io::Result<Owned> {
    sys::udp(v6)
}

/// How [`bind`] binds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BindFlags {
    /// An IPv6 address takes no IPv4 datagrams.
    pub v6_only: bool,
    /// Another socket with this flag can have the same address; who gets the datagrams is up to the system.
    pub reuse_addr: bool,
    /// Other sockets with this flag can have the same port: the system gives each a part of the datagrams
    /// (Linux; an error of the kind `Unsupported` elsewhere).
    pub reuse_port: bool,
}

/// Binds the UDP socket `s` to `addr`.
pub fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> io::Result<()> {
    sys::bind(s, addr, flags)
}

/// From now on the socket `s` sends to `addr` only, and takes datagrams from there only.
pub fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> io::Result<()> {
    sys::connect(s, addr)
}

/// Ends [`connect`].
pub fn disconnect(s: Borrowed<'_>) -> io::Result<()> {
    sys::disconnect(s)
}

/// Sends one datagram, the bytes of `parts`, to `to` (`None`: to the peer of a connected socket). An error of the
/// kind `WouldBlock`: the system has no room for it now ([`no_room`]: nor has its network card).
pub fn send(s: Borrowed<'_>, parts: &[IoSlice<'_>], to: Option<&SocketAddr>) -> io::Result<()> {
    sys::send(s, parts, to)
}

/// The queue of the network card was full for a [`send`] (ENOBUFS). No event tells when it has room again.
pub fn no_room(e: &io::Error) -> bool {
    #[cfg(unix)]
    return e.raw_os_error() == Some(libc::ENOBUFS);
    #[cfg(windows)]
    return e.raw_os_error() == Some(windows_sys::Win32::Networking::WinSock::WSAENOBUFS);
}

/// A datagram that went out before did not arrive, and [`receive`] says so, on Windows also for a socket with no
/// connect. libuv does not tell a program there.
pub fn is_echo(e: &io::Error) -> bool {
    #[cfg(windows)]
    use windows_sys::Win32::Networking::WinSock::{WSAECONNRESET, WSAENETRESET};
    #[cfg(windows)]
    let echoes = [WSAECONNRESET, WSAENETRESET];
    #[cfg(not(windows))]
    let echoes: [i32; 0] = [];
    e.raw_os_error().is_some_and(|n| echoes.contains(&n))
}

/// Takes the next datagram: its size in `to`, and who sent it. What `to` has no room for is lost. An error of the
/// kind `WouldBlock`: there is none.
pub fn receive(s: Borrowed<'_>, to: &mut [u8]) -> io::Result<(usize, Option<SocketAddr>)> {
    sys::receive(s, to)
}

/// SO_BROADCAST.
pub fn set_broadcast(s: Borrowed<'_>, on: bool) -> io::Result<()> {
    sys::set_broadcast(s, on)
}

/// An option of the socket with a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hops {
    /// How many routers a datagram passes: 1 to 255.
    Ttl,
    /// The same for a datagram to a group: 0 to 255.
    Multicast,
    /// Not 0: this machine gets its own datagrams to a group.
    Loop,
}

/// Sets `what` of the socket `s`, which is one for IPv6 with `v6`.
pub fn set_hops(s: Borrowed<'_>, v6: bool, what: Hops, value: i32) -> io::Result<()> {
    sys::set_hops(s, v6, what, value)
}

/// Datagrams to an IPv4 group leave at the interface with the address `via` (0.0.0.0: the system picks one).
pub fn set_interface4(s: Borrowed<'_>, via: Ipv4Addr) -> io::Result<()> {
    sys::set_interface4(s, via)
}

/// Datagrams to an IPv6 group leave at the interface with the number `via` (0: the system picks one).
pub fn set_interface6(s: Borrowed<'_>, via: u32) -> io::Result<()> {
    sys::set_interface6(s, via)
}

/// Joins the IPv4 group `group` at the interface with the address `via`, or leaves it; with `source` only for the
/// datagrams from there.
pub fn join4(
    s: Borrowed<'_>,
    group: Ipv4Addr,
    via: Ipv4Addr,
    source: Option<Ipv4Addr>,
    join: bool,
) -> io::Result<()> {
    sys::join4(s, group, via, source, join)
}

/// Joins the IPv6 group `group` at the interface with the number `via`, or leaves it; with `source` only for the
/// datagrams from there.
pub fn join6(
    s: Borrowed<'_>,
    group: Ipv6Addr,
    via: u32,
    source: Option<Ipv6Addr>,
    join: bool,
) -> io::Result<()> {
    sys::join6(s, group, via, source, join)
}

/// The size of the buffer of the system for the datagrams that came (`receives`) or that are to go.
pub fn buffer_size(s: Borrowed<'_>, receives: bool) -> io::Result<i32> {
    sys::buffer_size(s, receives)
}

/// Sets [`buffer_size`]. (Linux takes twice the number.)
pub fn set_buffer_size(s: Borrowed<'_>, receives: bool, size: i32) -> io::Result<()> {
    sys::set_buffer_size(s, receives, size)
}

#[cfg(test)]
mod tests {
    use std::net::UdpSocket;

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

    /// A bound one, and its address.
    fn bound(flags: BindFlags) -> (Owned, SocketAddr) {
        let s = udp(false).unwrap();
        bind(borrowed(&s), &lo(0), flags).unwrap();
        let at = address(&s);
        (s, at)
    }

    fn address(s: &Owned) -> SocketAddr {
        UdpSocket::from(s.try_clone().unwrap())
            .local_addr()
            .unwrap()
    }

    fn wait(s: &Owned) -> (Vec<u8>, SocketAddr) {
        let mut to = [0; 2048];
        for _ in 0..2_000 {
            match receive(borrowed(s), &mut to) {
                Ok((n, from)) => return (to[..n].to_vec(), from.unwrap()),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        }
        panic!("no datagram came");
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_datagram_goes_in_parts_and_comes_whole() {
        let (a, at_a) = bound(BindFlags::default());
        let (b, at_b) = bound(BindFlags::default());
        let none = receive(borrowed(&a), &mut [0; 8]).unwrap_err();
        assert_eq!(none.kind(), io::ErrorKind::WouldBlock);
        let parts = [IoSlice::new(b"ab"), IoSlice::new(b""), IoSlice::new(b"cde")];
        send(borrowed(&b), &parts, Some(&at_a)).unwrap();
        assert_eq!(wait(&a), (b"abcde".to_vec(), at_b));
        send(borrowed(&b), &parts[..1], Some(&at_a)).unwrap();
        assert_eq!(wait(&a), (b"ab".to_vec(), at_b));
        // (an empty one is one)
        send(borrowed(&b), &parts[1..2], Some(&at_a)).unwrap();
        assert_eq!(wait(&a), (Vec::new(), at_b));
        let large = vec![0; 70_000];
        send(borrowed(&b), &[IoSlice::new(&large)], Some(&at_a)).unwrap_err();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_connected_socket_needs_no_address() {
        let (a, at_a) = bound(BindFlags::default());
        let (b, at_b) = bound(BindFlags::default());
        connect(borrowed(&b), &at_a).unwrap();
        for parts in [
            &[IoSlice::new(b"x")][..],
            &[IoSlice::new(b"x"), IoSlice::new(b"y")],
        ] {
            send(borrowed(&b), parts, None).unwrap();
            assert_eq!(wait(&a).1, at_b);
        }
        disconnect(borrowed(&b)).unwrap();
        send(borrowed(&b), &[IoSlice::new(b"x")], None).unwrap_err();
        send(borrowed(&b), &[IoSlice::new(b"z")], Some(&at_a)).unwrap();
        assert_eq!(wait(&a).0, b"z");
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn the_options_of_a_socket() {
        let (a, at) = bound(BindFlags::default());
        let other = udp(false).unwrap();
        let used = bind(borrowed(&other), &at, BindFlags::default()).unwrap_err();
        assert_eq!(used.kind(), io::ErrorKind::AddrInUse);
        let only = BindFlags {
            v6_only: true,
            ..BindFlags::default()
        };
        let e = bind(borrowed(&other), &lo(0), only).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let s = borrowed(&a);
        set_broadcast(s, true).unwrap();
        set_hops(s, false, Hops::Ttl, 16).unwrap();
        set_hops(s, false, Hops::Multicast, 0).unwrap();
        set_hops(s, false, Hops::Loop, 1).unwrap();
        for (what, bad) in [(Hops::Ttl, 0), (Hops::Ttl, 256), (Hops::Multicast, 256)] {
            let e = set_hops(s, false, what, bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{what:?}");
        }
        for receives in [true, false] {
            set_buffer_size(s, receives, 10_000).unwrap();
            assert!(buffer_size(s, receives).unwrap() >= 10_000);
        }
        let shared = BindFlags {
            reuse_addr: true,
            ..BindFlags::default()
        };
        let (_one, at) = bound(shared);
        let two = udp(false).unwrap();
        bind(borrowed(&two), &at, shared).unwrap();
    }

    /// The system reads the size of an address in the address itself there.
    #[test]
    #[cfg(target_os = "macos")]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_source_of_an_ipv6_group() {
        let s = udp(true).unwrap();
        bind(
            borrowed(&s),
            &(Ipv6Addr::UNSPECIFIED, 0).into(),
            BindFlags::default(),
        )
        .unwrap();
        let (group, source) = ("ff3e::1234".parse().unwrap(), Ipv6Addr::LOCALHOST);
        let lo = crate::socket::interface_index("lo0");
        for join in [true, false] {
            join6(borrowed(&s), group, lo, Some(source), join).unwrap();
        }
    }

    /// Nobody is at the port: a connected socket hears of it, at once on each system.
    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_port_with_nobody() {
        let (s, _) = bound(BindFlags::default());
        // It keeps the port, and takes datagrams only of itself. (Windows drops those of others without a word.)
        let (own, at) = bound(BindFlags::default());
        connect(borrowed(&own), &at).unwrap();
        #[cfg(windows)]
        drop(own);
        connect(borrowed(&s), &at).unwrap();
        send(borrowed(&s), &[IoSlice::new(b"x")], None).unwrap();
        for _ in 0..2_000 {
            let e = receive(borrowed(&s), &mut [0; 8]).unwrap_err();
            if e.kind() != io::ErrorKind::WouldBlock {
                assert_eq!(is_echo(&e), cfg!(windows), "{e}");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the socket heard nothing");
    }

    #[test]
    #[cfg_attr(miri, ignore)] // (Miri has no sockets)
    fn a_group_that_is_none() {
        let (a, _) = bound(BindFlags::default());
        let (any, no_group) = (Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(10, 1, 2, 3));
        join4(borrowed(&a), no_group, any, None, true).unwrap_err();
        join4(borrowed(&a), no_group, any, Some(any), true).unwrap_err();
        let group = Ipv6Addr::LOCALHOST;
        join6(borrowed(&a), group, 0, None, true).unwrap_err();
        join6(borrowed(&a), group, 0, Some(group), true).unwrap_err();
    }
}
