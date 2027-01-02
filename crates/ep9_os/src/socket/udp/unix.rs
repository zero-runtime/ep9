//! [`super`] on Linux and macOS. Each unsafe block is a call of the C library with memory that this function
//! owns or borrows for the call.

use std::ffi::{c_int, c_void};
use std::io::{Error, ErrorKind, IoSlice, Result};
use std::mem::{MaybeUninit, zeroed};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::os::fd::{AsFd as _, AsRawFd as _, OwnedFd};

use libc::{sockaddr_in, sockaddr_in6, sockaddr_storage};

use super::super::sys::{Raw, check, get, invalid, open, set, small};
use super::{BindFlags, Borrowed, Hops};
use crate::sys::clib;

#[cfg(target_os = "macos")]
const SHARED: c_int = libc::SO_REUSEPORT;
#[cfg(not(target_os = "macos"))]
const SHARED: c_int = libc::SO_REUSEADDR;
#[cfg(target_os = "macos")]
const GROUP6: [c_int; 2] = [libc::IPV6_LEAVE_GROUP, libc::IPV6_JOIN_GROUP];
#[cfg(not(target_os = "macos"))]
const GROUP6: [c_int; 2] = [libc::IPV6_DROP_MEMBERSHIP, libc::IPV6_ADD_MEMBERSHIP];

pub(super) fn udp(v6: bool) -> Result<OwnedFd> {
    let family = if v6 { libc::AF_INET6 } else { libc::AF_INET };
    open(family, libc::SOCK_DGRAM)
}

/// The UDP socket with the descriptor `fd` that the program has from somewhere else (`uv_udp_open`): from now on it
/// never blocks, others can have its address too, and the value closes it.
pub fn adopt(fd: i32) -> Result<OwnedFd> {
    let s = super::super::sys::adopt(fd)?;
    set(s.as_fd(), libc::SOL_SOCKET, SHARED, 1)?;
    Ok(s)
}

pub(super) fn bind(s: Borrowed<'_>, addr: &SocketAddr, flags: BindFlags) -> Result<()> {
    if flags.v6_only && !addr.is_ipv6() {
        return Err(invalid());
    }
    if flags.reuse_addr {
        set(s, libc::SOL_SOCKET, SHARED, 1)?;
    }
    if flags.reuse_port {
        // (on macOS the newest socket gets all datagrams: libuv refuses it there)
        if !cfg!(target_os = "linux") {
            return Err(Error::from_raw_os_error(libc::ENOTSUP));
        }
        set(s, libc::SOL_SOCKET, libc::SO_REUSEPORT, 1)?;
    }
    if flags.v6_only {
        set(s, libc::IPPROTO_IPV6, libc::IPV6_V6ONLY, 1)?;
    }
    let to = Raw::of(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    match check(unsafe { clib::bind(s.as_raw_fd(), to.at(), to.1) }) {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => Err(invalid()),
        Err(e) => Err(e),
    }
}

/// `f` again while a signal stops it.
fn again(mut f: impl FnMut() -> libc::ssize_t) -> Result<usize> {
    loop {
        match usize::try_from(f()) {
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

pub(super) fn connect(s: Borrowed<'_>, addr: &SocketAddr) -> Result<()> {
    let to = Raw::of(addr);
    // SAFETY: `to` lives for the call, and the size is that of its address.
    again(|| unsafe { clib::connect(s.as_raw_fd(), to.at(), to.1) } as isize).map(|_| ())
}

pub(super) fn disconnect(s: Borrowed<'_>) -> Result<()> {
    // SAFETY: the struct is plain numbers, and 0 is a value of each. Its family is then AF_UNSPEC.
    let none: libc::sockaddr = unsafe { zeroed() };
    let len = small::<libc::sockaddr>();
    // SAFETY: `none` lives for the call, and the size is its own.
    match again(|| unsafe { clib::connect(s.as_raw_fd(), &raw const none, len) } as isize) {
        // (macOS ends the connection, and then says that it knows no such address)
        Err(e)
            if cfg!(target_os = "macos")
                && matches!(e.raw_os_error(), Some(libc::EAFNOSUPPORT | libc::EINVAL)) =>
        {
            Ok(())
        }
        r => r.map(|_| ()),
    }
}

pub(super) fn send(s: Borrowed<'_>, parts: &[IoSlice<'_>], to: Option<&SocketAddr>) -> Result<()> {
    let to = to.map(Raw::of);
    let (at, len) = to
        .as_ref()
        .map_or((std::ptr::null(), 0), |to| (to.at(), to.1));
    let fd = s.as_raw_fd();
    let r = match parts {
        // SAFETY: the bytes and the address live for the call, and the sizes are theirs.
        [one] => again(|| unsafe { clib::sendto(fd, one.as_ptr().cast(), one.len(), 0, at, len) }),
        all => {
            // SAFETY: the struct is numbers and pointers, and 0 is a value of each.
            let mut m: libc::msghdr = unsafe { zeroed() };
            m.msg_name = at.cast_mut().cast();
            m.msg_namelen = len;
            // (an IoSlice is an iovec: std says so)
            m.msg_iov = all.as_ptr().cast_mut().cast();
            m.msg_iovlen = all.len() as _;
            // SAFETY: the list, its bytes and the address live for the call, which only reads them.
            again(|| unsafe { clib::sendmsg(fd, &raw const m, 0) })
        }
    };
    r.map(|_| ())
}

/// The address that the system wrote to `from`.
fn address(from: &sockaddr_storage) -> Option<SocketAddr> {
    let at = (&raw const *from).cast::<c_void>();
    match c_int::from(from.ss_family) {
        libc::AF_INET => {
            // SAFETY: a storage has room for each address and is aligned for it, and this family says which.
            let a = unsafe { at.cast::<sockaddr_in>().read() };
            let ip = Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes());
            Some((ip, u16::from_be(a.sin_port)).into())
        }
        libc::AF_INET6 => {
            // SAFETY: as above.
            let a = unsafe { at.cast::<sockaddr_in6>().read() };
            let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
            let port = u16::from_be(a.sin6_port);
            Some(SocketAddrV6::new(ip, port, a.sin6_flowinfo, a.sin6_scope_id).into())
        }
        _ => None,
    }
}

pub(super) fn receive(s: Borrowed<'_>, to: &mut [u8]) -> Result<(usize, Option<SocketAddr>)> {
    let mut from = MaybeUninit::<sockaddr_storage>::zeroed();
    let fd = s.as_raw_fd();
    let n = again(|| {
        let mut len = small::<sockaddr_storage>();
        let at = from.as_mut_ptr().cast();
        // SAFETY: the 2 places live for the call, and the call gets their sizes.
        unsafe { clib::recvfrom(fd, to.as_mut_ptr().cast(), to.len(), 0, at, &raw mut len) }
    })?;
    // SAFETY: plain numbers that were 0, so each of them has a value.
    Ok((n, address(unsafe { from.assume_init_ref() })))
}

pub(super) fn set_broadcast(s: Borrowed<'_>, on: bool) -> Result<()> {
    set(s, libc::SOL_SOCKET, libc::SO_BROADCAST, c_int::from(on))
}

pub(super) fn set_hops(s: Borrowed<'_>, v6: bool, what: Hops, value: i32) -> Result<()> {
    if value > 255 || value < i32::from(what == Hops::Ttl) {
        return Err(invalid());
    }
    let (v4_name, v6_name) = match what {
        Hops::Ttl => (libc::IP_TTL, libc::IPV6_UNICAST_HOPS),
        Hops::Multicast => (libc::IP_MULTICAST_TTL, libc::IPV6_MULTICAST_HOPS),
        Hops::Loop => (libc::IP_MULTICAST_LOOP, libc::IPV6_MULTICAST_LOOP),
    };
    match v6 {
        true => set(s, libc::IPPROTO_IPV6, v6_name, value),
        false => set(s, libc::IPPROTO_IP, v4_name, value),
    }
}

/// An option whose value is a struct of the system.
fn set_struct<T>(s: Borrowed<'_>, level: c_int, name: c_int, value: &T) -> Result<()> {
    let to = (&raw const *value).cast::<c_void>();
    // SAFETY: `value` lives for the call, and the size is its own.
    let r = unsafe { clib::setsockopt(s.as_raw_fd(), level, name, to, small::<T>()) };
    check(r).map(|_| ())
}

fn raw4(a: Ipv4Addr) -> libc::in_addr {
    libc::in_addr {
        s_addr: u32::from_ne_bytes(a.octets()),
    }
}

pub(super) fn set_interface4(s: Borrowed<'_>, via: Ipv4Addr) -> Result<()> {
    set_struct(s, libc::IPPROTO_IP, libc::IP_MULTICAST_IF, &raw4(via))
}

pub(super) fn set_interface6(s: Borrowed<'_>, via: u32) -> Result<()> {
    set_struct(s, libc::IPPROTO_IPV6, libc::IPV6_MULTICAST_IF, &via)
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
            true => libc::IP_ADD_MEMBERSHIP,
            false => libc::IP_DROP_MEMBERSHIP,
        };
        let how = libc::ip_mreq {
            imr_multiaddr: group,
            imr_interface: via,
        };
        return set_struct(s, libc::IPPROTO_IP, name, &how);
    };
    let name = match join {
        true => libc::IP_ADD_SOURCE_MEMBERSHIP,
        false => libc::IP_DROP_SOURCE_MEMBERSHIP,
    };
    let how = libc::ip_mreq_source {
        imr_multiaddr: group,
        imr_interface: via,
        imr_sourceaddr: raw4(source),
    };
    set_struct(s, libc::IPPROTO_IP, name, &how)
}

pub(super) fn join6(
    s: Borrowed<'_>,
    group: Ipv6Addr,
    via: u32,
    source: Option<Ipv6Addr>,
    join: bool,
) -> Result<()> {
    let Some(source) = source else {
        let how = libc::ipv6_mreq {
            ipv6mr_multiaddr: libc::in6_addr {
                s6_addr: group.octets(),
            },
            ipv6mr_interface: via as _,
        };
        let [leave, enter] = GROUP6;
        let name = if join { enter } else { leave };
        return set_struct(s, libc::IPPROTO_IPV6, name, &how);
    };
    let name = match join {
        true => libc::MCAST_JOIN_SOURCE_GROUP,
        false => libc::MCAST_LEAVE_SOURCE_GROUP,
    };
    let how = libc::group_source_req {
        gsr_interface: via,
        gsr_group: Raw::of(&(group, 0).into()).0,
        gsr_source: Raw::of(&(source, 0).into()).0,
    };
    set_struct(s, libc::IPPROTO_IPV6, name, &how)
}

fn buffer(receives: bool) -> c_int {
    match receives {
        true => libc::SO_RCVBUF,
        false => libc::SO_SNDBUF,
    }
}

pub(super) fn buffer_size(s: Borrowed<'_>, receives: bool) -> Result<i32> {
    get(s, libc::SOL_SOCKET, buffer(receives))
}

pub(super) fn set_buffer_size(s: Borrowed<'_>, receives: bool, size: i32) -> Result<()> {
    set(s, libc::SOL_SOCKET, buffer(receives), size)
}
