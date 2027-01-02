//! [`super`] on Windows. Each unsafe block is a call of WinSock with memory that this function owns or borrows
//! for the call.

use std::io::{Error, IoSlice, Result};
use std::mem::zeroed;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::os::windows::io::OwnedSocket;
use std::ptr::null_mut;

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, GROUP_SOURCE_REQ, IN_ADDR, IN_ADDR_0, IN6_ADDR, IN6_ADDR_0,
    IP_ADD_MEMBERSHIP, IP_ADD_SOURCE_MEMBERSHIP, IP_DROP_MEMBERSHIP, IP_DROP_SOURCE_MEMBERSHIP,
    IP_MREQ, IP_MREQ_SOURCE, IP_MULTICAST_IF, IP_MULTICAST_LOOP, IP_MULTICAST_TTL, IP_TTL,
    IPPROTO_IP, IPPROTO_IPV6, IPPROTO_UDP, IPV6_ADD_MEMBERSHIP, IPV6_DROP_MEMBERSHIP, IPV6_MREQ,
    IPV6_MULTICAST_HOPS, IPV6_MULTICAST_IF, IPV6_MULTICAST_LOOP, IPV6_UNICAST_HOPS, IPV6_V6ONLY,
    MCAST_JOIN_SOURCE_GROUP, MCAST_LEAVE_SOURCE_GROUP, SO_BROADCAST, SO_RCVBUF, SO_REUSEADDR,
    SO_SNDBUF, SOCK_DGRAM, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_STORAGE, SOL_SOCKET,
    WSABUF, WSAEINVAL, WSAEMSGSIZE, WSAEOPNOTSUPP, WSASendTo, bind as sys_bind,
    connect as sys_connect, recvfrom, setsockopt,
};

use super::super::sys::{Raw, check, get, last, open, raw, set, small};
use super::{BindFlags, Borrowed, Hops};

fn invalid() -> Error {
    Error::from_raw_os_error(WSAEINVAL)
}

pub(super) fn udp(v6: bool) -> Result<OwnedSocket> {
    open(v6, SOCK_DGRAM, IPPROTO_UDP)
}

pub(super) fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> Result<()> {
    if flags.reuse_port {
        return Err(Error::from_raw_os_error(WSAEOPNOTSUPP));
    }
    if flags.v6_only && !addr.is_ipv6() {
        return Err(invalid());
    }
    if flags.reuse_addr {
        set(s, SOL_SOCKET, SO_REUSEADDR, 1)?;
    }
    if addr.is_ipv6() && !flags.v6_only {
        // (libuv goes on with an error: the address still works)
        let _ = set(s, IPPROTO_IPV6, IPV6_V6ONLY, 0);
    }
    let to = Raw::of(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    check(unsafe { sys_bind(raw(s), to.at(), to.1) })
}

/// Windows sends nothing to the address "any": libuv takes this machine for it.
fn target(addr: &SocketAddr) -> Raw {
    let mut addr = *addr;
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    Raw::of(&addr)
}

pub(super) fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> Result<()> {
    let to = target(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    check(unsafe { sys_connect(raw(s), to.at(), to.1) })
}

pub(super) fn disconnect(s: Borrowed<'_>) -> Result<()> {
    // SAFETY: the struct is plain numbers, and 0 is a value of each. Its family is then AF_UNSPEC.
    let none: SOCKADDR_STORAGE = unsafe { zeroed() };
    // SAFETY: `none` lives for the call, and the size is its own.
    check(unsafe {
        sys_connect(
            raw(s),
            (&raw const none).cast(),
            small::<SOCKADDR_STORAGE>(),
        )
    })
}

pub(super) fn send(s: Borrowed<'_>, parts: &[IoSlice<'_>], to: Option<&SocketAddr>) -> Result<()> {
    let to = to.map(target);
    let (at, len) = to
        .as_ref()
        .map_or((std::ptr::null(), 0), |to| (to.at(), to.1));
    let count = u32::try_from(parts.len()).unwrap_or(u32::MAX);
    let mut n = 0u32;
    // SAFETY: an IoSlice is a WSABUF (std says so); the list, its bytes and the address live for the call, which
    // only reads them. No OVERLAPPED: the call ends with the datagram.
    check(unsafe {
        WSASendTo(
            raw(s),
            parts.as_ptr().cast::<WSABUF>(),
            count,
            &raw mut n,
            0,
            at,
            len,
            null_mut(),
            None,
        )
    })
}

/// The address that the system wrote to `from`.
fn address(from: &SOCKADDR_STORAGE) -> Option<SocketAddr> {
    let at = &raw const *from;
    match from.ss_family {
        AF_INET => {
            // SAFETY: a storage has room for each address and is aligned for it, and this family says which.
            let a = unsafe { at.cast::<SOCKADDR_IN>().read() };
            // SAFETY: each view of an IN_ADDR is numbers.
            let ip = Ipv4Addr::from(unsafe { a.sin_addr.S_un.S_addr }.to_ne_bytes());
            Some((ip, u16::from_be(a.sin_port)).into())
        }
        AF_INET6 => {
            // SAFETY: as above.
            let a = unsafe { at.cast::<SOCKADDR_IN6>().read() };
            // SAFETY: each view of these is numbers.
            let (ip, scope) = unsafe { (a.sin6_addr.u.Byte, a.Anonymous.sin6_scope_id) };
            let port = u16::from_be(a.sin6_port);
            Some(SocketAddrV6::new(ip.into(), port, a.sin6_flowinfo, scope).into())
        }
        _ => None,
    }
}

pub(super) fn receive(s: Borrowed<'_>, to: &mut [u8]) -> Result<(usize, Option<SocketAddr>)> {
    let size = i32::try_from(to.len()).unwrap_or(i32::MAX);
    // SAFETY: the struct is plain numbers, and 0 is a value of each.
    let mut from: SOCKADDR_STORAGE = unsafe { zeroed() };
    let mut len = small::<SOCKADDR_STORAGE>();
    let at = (&raw mut from).cast::<SOCKADDR>();
    // SAFETY: the 2 places live for the call, and the call gets their sizes.
    let n = unsafe { recvfrom(raw(s), to.as_mut_ptr(), size, 0, at, &raw mut len) };
    if let Ok(n) = usize::try_from(n) {
        return Ok((n, address(&from)));
    }
    let e = last();
    match e.raw_os_error() {
        Some(WSAEMSGSIZE) => Ok((to.len(), address(&from))),
        _ => Err(e),
    }
}

pub(super) fn set_broadcast(s: Borrowed<'_>, on: bool) -> Result<()> {
    set(s, SOL_SOCKET, SO_BROADCAST, i32::from(on))
}

pub(super) fn set_hops(s: Borrowed<'_>, v6: bool, what: Hops, value: i32) -> Result<()> {
    // (the limits of libuv here)
    let is_right = match what {
        Hops::Ttl => (1..=255).contains(&value),
        Hops::Multicast => (-1..=255).contains(&value),
        Hops::Loop => true,
    };
    if !is_right {
        return Err(invalid());
    }
    let (v4_name, v6_name) = match what {
        Hops::Ttl => (IP_TTL, IPV6_UNICAST_HOPS),
        Hops::Multicast => (IP_MULTICAST_TTL, IPV6_MULTICAST_HOPS),
        Hops::Loop => (IP_MULTICAST_LOOP, IPV6_MULTICAST_LOOP),
    };
    match v6 {
        true => set(s, IPPROTO_IPV6, v6_name, value),
        false => set(s, IPPROTO_IP, v4_name, value),
    }
}

/// An option whose value is a struct of the system.
fn set_struct<T>(s: Borrowed<'_>, level: i32, name: i32, value: &T) -> Result<()> {
    let to = (&raw const *value).cast::<u8>();
    // SAFETY: `value` lives for the call, and the size is its own.
    check(unsafe { setsockopt(raw(s), level, name, to, small::<T>()) })
}

fn raw4(a: Ipv4Addr) -> IN_ADDR {
    IN_ADDR {
        S_un: IN_ADDR_0 {
            S_addr: u32::from_ne_bytes(a.octets()),
        },
    }
}

pub(super) fn set_interface4(s: Borrowed<'_>, via: Ipv4Addr) -> Result<()> {
    set_struct(s, IPPROTO_IP, IP_MULTICAST_IF, &raw4(via))
}

pub(super) fn set_interface6(s: Borrowed<'_>, via: u32) -> Result<()> {
    set_struct(s, IPPROTO_IPV6, IPV6_MULTICAST_IF, &via)
}

pub(super) fn join4(
    s: Borrowed<'_>,
    group: Ipv4Addr,
    via: Ipv4Addr,
    source: Option<Ipv4Addr>,
    join: bool,
) -> Result<()> {
    let (group, via) = (raw4(group), raw4(via));
    let Some(source) = source else {
        let name = match join {
            true => IP_ADD_MEMBERSHIP,
            false => IP_DROP_MEMBERSHIP,
        };
        let how = IP_MREQ {
            imr_multiaddr: group,
            imr_interface: via,
        };
        return set_struct(s, IPPROTO_IP, name, &how);
    };
    let name = match join {
        true => IP_ADD_SOURCE_MEMBERSHIP,
        false => IP_DROP_SOURCE_MEMBERSHIP,
    };
    let how = IP_MREQ_SOURCE {
        imr_multiaddr: group,
        imr_interface: via,
        imr_sourceaddr: raw4(source),
    };
    set_struct(s, IPPROTO_IP, name, &how)
}

pub(super) fn join6(
    s: Borrowed<'_>,
    group: Ipv6Addr,
    via: u32,
    source: Option<Ipv6Addr>,
    join: bool,
) -> Result<()> {
    let Some(source) = source else {
        let how = IPV6_MREQ {
            ipv6mr_multiaddr: IN6_ADDR {
                u: IN6_ADDR_0 {
                    Byte: group.octets(),
                },
            },
            ipv6mr_interface: via,
        };
        let name = match join {
            true => IPV6_ADD_MEMBERSHIP,
            false => IPV6_DROP_MEMBERSHIP,
        };
        return set_struct(s, IPPROTO_IPV6, name, &how);
    };
    let name = match join {
        true => MCAST_JOIN_SOURCE_GROUP,
        false => MCAST_LEAVE_SOURCE_GROUP,
    };
    let how = GROUP_SOURCE_REQ {
        gsr_interface: via,
        gsr_group: Raw::of(&(group, 0).into()).0,
        gsr_source: Raw::of(&(source, 0).into()).0,
    };
    set_struct(s, IPPROTO_IPV6, name.cast_signed(), &how)
}

fn buffer(receives: bool) -> i32 {
    match receives {
        true => SO_RCVBUF,
        false => SO_SNDBUF,
    }
}

pub(super) fn buffer_size(s: Borrowed<'_>, receives: bool) -> Result<i32> {
    get(s, SOL_SOCKET, buffer(receives))
}

pub(super) fn set_buffer_size(s: Borrowed<'_>, receives: bool, size: i32) -> Result<()> {
    set(s, SOL_SOCKET, buffer(receives), size)
}
