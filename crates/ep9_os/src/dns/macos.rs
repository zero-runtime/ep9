// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/ares_sysconfig_mac.c (1.34.9, in Node.js v24.22.1).

//! The name servers of macOS: `dns_configuration_copy` of libSystem. No header of the system names it, but
//! `scutil --dns` and c-ares use it. It is looked up, so a system without it gives no servers.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};

use super::Servers;

/// `dns_resolver_t`: each field follows the one before it with at most 4 bytes of alignment.
#[repr(C, packed(4))]
struct Resolver {
    /// Null: it is for any name.
    domain: *const c_char,
    server_count: i32,
    servers: *const *const libc::sockaddr,
    port: u16,
    search_count: i32,
    search: *const *const c_char,
    sort_count: i32,
    sort: *const *const c_void,
    options: *const c_char,
    timeout: u32,
    order: u32,
    interface: u32,
    flags: u32,
    reach: u32,
    reserved: [u32; 5],
}

/// `dns_config_t`.
#[repr(C, packed(4))]
struct Config {
    count: i32,
    resolvers: *const *const Resolver,
    scoped_count: i32,
    scoped: *const *const Resolver,
    reserved: [u32; 5],
}

/// `kSCNetworkFlagsReachable`, `kSCNetworkReachabilityFlagsConnectionOnTraffic`.
const REACHABLE: u32 = 1 << 1 | 1 << 3;

/// A text of the system.
///
/// # Safety
/// `p` is null or a C string that lives for the call.
unsafe fn text(p: *const c_char) -> Option<String> {
    // SAFETY: the caller says so.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// The address at `sa`, with the number `interface` if it is good at one interface only.
///
/// # Safety
/// `sa` is null or an address with the size of its family.
unsafe fn address(sa: *const libc::sockaddr, interface: u32) -> Option<SocketAddr> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: each address starts with its size and its family.
    match c_int::from(unsafe { (&raw const (*sa).sa_family).read_unaligned() }) {
        libc::AF_INET => {
            // SAFETY: the family says that it is a sockaddr_in.
            let a = unsafe { sa.cast::<libc::sockaddr_in>().read_unaligned() };
            let ip = Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes());
            Some((ip, u16::from_be(a.sin_port)).into())
        }
        libc::AF_INET6 => {
            // SAFETY: the family says that it is a sockaddr_in6.
            let a = unsafe { sa.cast::<libc::sockaddr_in6>().read_unaligned() };
            let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
            let scope = if ip.is_unicast_link_local() {
                interface
            } else {
                0
            };
            Some(SocketAddrV6::new(ip, u16::from_be(a.sin6_port), 0, scope).into())
        }
        _ => None,
    }
}

pub(super) fn servers() -> Option<Servers> {
    type Copy = unsafe extern "C" fn() -> *mut Config;
    type Free = unsafe extern "C" fn(*mut Config);
    let find = |name: &CStr| {
        // SAFETY: `name` is a C string. libSystem is in each process, and is never unloaded.
        let p = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!p.is_null()).then_some(p)
    };
    let (copy, free) = (
        find(c"dns_configuration_copy")?,
        find(c"dns_configuration_free")?,
    );
    // SAFETY: the two functions have these types (dnsinfo.h of the configd sources).
    let (copy, free) = unsafe {
        (
            std::mem::transmute::<*mut c_void, Copy>(copy),
            std::mem::transmute::<*mut c_void, Free>(free),
        )
    };
    // SAFETY: it takes nothing, and gives a new block or null.
    let config = unsafe { copy() };
    if config.is_null() {
        return None;
    }
    let mut out = Servers::default();
    // SAFETY: the block is there until `free`, its counts are those of its lists, and nobody else has it. It has no
    // alignment for its pointers, so each read is one for any place.
    unsafe {
        let c = config.read_unaligned();
        for i in 0..usize::try_from(c.count).unwrap_or(0) {
            let r = c.resolvers.add(i).read_unaligned();
            if r.is_null() {
                continue;
            }
            let r = r.read_unaligned();
            let count = usize::try_from(r.server_count).unwrap_or(0);
            if !r.domain.is_null() || r.reach & REACHABLE == 0 || count == 0 {
                continue;
            }
            out.options.extend(text(r.options));
            for j in 0..count {
                let Some(mut a) = address(r.servers.add(j).read_unaligned(), r.interface) else {
                    continue;
                };
                if a.port() == 0 {
                    a.set_port(r.port);
                }
                let (ip, known) = (a.ip(), &out.servers);
                let is_new = !known.iter().any(|k| k.ip() == ip && k.port() == a.port());
                if is_new && !matches!(ip, IpAddr::V4(v4) if v4.is_unspecified()) {
                    out.servers.push(a);
                }
            }
        }
        free(config);
    }
    Some(out)
}

const _: () = assert!(size_of::<Resolver>() == 96 && size_of::<Config>() == 44);
