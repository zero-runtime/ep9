// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/ares_sysconfig_win.c (1.34.9, in Node.js v24.22.1).

//! The name servers of Windows: those of each adapter that is up. The one whose route costs least is the first,
//! because a server often answers only who asks it over its own adapter.

use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::ptr::null;

use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GAA_FLAG_SKIP_UNICAST, GetAdaptersAddresses,
    GetBestRoute2, IP_ADAPTER_ADDRESSES_LH, MIB_IPFORWARD_ROW2,
};
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET,
};

use super::Servers;

/// The cost of the way to `to` over the adapter `luid`, whose own cost is `own`.
fn cost(luid: &NET_LUID_LH, to: &SOCKADDR_INET, own: u32) -> u32 {
    let mut row = MIB_IPFORWARD_ROW2::default();
    let mut source = SOCKADDR_INET::default();
    // SAFETY: all pointers are to values that live for the call; null: no wish for the source address.
    let r = unsafe { GetBestRoute2(luid, 0, null(), to, 0, &raw mut row, &raw mut source) };
    match r {
        0 => row.Metric.saturating_add(own),
        _ => u32::MAX,
    }
}

/// The address at `sa`, as both the system and std have it.
///
/// # Safety
/// `sa` is an address with the size of its family.
unsafe fn address(sa: *const SOCKADDR, interface: u32) -> Option<(SocketAddr, SOCKADDR_INET)> {
    let mut raw = SOCKADDR_INET::default();
    // SAFETY: each address starts with its family.
    match unsafe { (&raw const (*sa).sa_family).read_unaligned() } {
        AF_INET => {
            // SAFETY: the family says that it is a SOCKADDR_IN.
            let a = unsafe { sa.cast::<SOCKADDR_IN>().read_unaligned() };
            raw.Ipv4 = a;
            // SAFETY: all variants of the union are numbers.
            let ip = unsafe { a.sin_addr.S_un.S_addr }.to_ne_bytes();
            Some(((IpAddr::from(ip), u16::from_be(a.sin_port)).into(), raw))
        }
        AF_INET6 => {
            // SAFETY: the family says that it is a SOCKADDR_IN6.
            let a = unsafe { sa.cast::<SOCKADDR_IN6>().read_unaligned() };
            raw.Ipv6 = a;
            // SAFETY: all variants of the union are numbers.
            let ip = Ipv6Addr::from(unsafe { a.sin6_addr.u.Byte });
            let scope = if ip.is_unicast_link_local() {
                interface
            } else {
                0
            };
            let a = SocketAddrV6::new(ip, u16::from_be(a.sin6_port), 0, scope);
            Some((a.into(), raw))
        }
        _ => None,
    }
}

pub(super) fn servers() -> Option<Servers> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_UNICAST;
    let mut size = 16 << 10;
    // (units of 8 bytes: the entries need that alignment)
    let mut buf: Vec<u64>;
    loop {
        buf = vec![0; (size as usize).div_ceil(8)];
        // SAFETY: `buf` and `size` live for the call, and `size` is at most the size of `buf`.
        let r = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                null(),
                buf.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        match r {
            0 => break,
            ERROR_BUFFER_OVERFLOW => {}
            ERROR_NO_DATA => return Some(Servers::default()),
            _ => return None,
        }
    }
    let mut found: Vec<(u32, SocketAddr)> = Vec::new();
    let mut at: *const IP_ADAPTER_ADDRESSES_LH = buf.as_ptr().cast();
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list in `buf`, which lives until this returns.
        let a = unsafe { &*at };
        at = a.Next;
        if a.OperStatus != IfOperStatusUp {
            continue;
        }
        let mut one = a.FirstDnsServerAddress;
        while !one.is_null() {
            // SAFETY: an entry of the list in `buf`.
            let d = unsafe { &*one };
            one = d.Next;
            // SAFETY: the address of an entry has the size of its family.
            let Some((addr, raw)) = (unsafe { address(d.Address.lpSockaddr, a.Ipv6IfIndex) })
            else {
                continue;
            };
            let none = |ip: IpAddr| ip.is_unspecified() || ip == IpAddr::from([255; 4]);
            if !none(addr.ip()) {
                let own = if addr.is_ipv4() {
                    a.Ipv4Metric
                } else {
                    a.Ipv6Metric
                };
                found.push((cost(&a.Luid, &raw, own), addr));
            }
        }
    }
    found.sort_by_key(|f| f.0);
    let mut out = Servers::default();
    for (_, addr) in found {
        if !out.servers.contains(&addr) {
            out.servers.push(addr);
        }
    }
    Some(out)
}

pub(super) fn hosts_folder() -> Option<String> {
    let key = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters";
    crate::sys::registry_text(key, "DataBasePath")
}
