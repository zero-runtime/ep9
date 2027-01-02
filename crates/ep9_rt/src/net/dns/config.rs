// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/{ares_sysconfig,ares_sysconfig_files,ares_update_servers}.c (1.34.9, in Node.js v24.22.1).

//! Where the questions go: the settings of the system, as c-ares 1.34 reads them (`ares_sysconfig*.c`,
//! `ares_update_servers.c`).
//!
//! ```text
//!  Linux    /etc/resolv.conf, then the line `hosts` of /etc/nsswitch.conf, /etc/netsvc.conf and /etc/svc.conf
//!  macOS    dns_configuration_copy  (ep9_os)
//!  Windows  the adapters that are up (ep9_os)
//!  then     RES_OPTIONS of the environment
//! ```
//!
//! The domains to search and the order of addresses are not read: no question of node uses them.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV6};

/// The port of a name server that no setting gives.
pub(crate) const PORT: u16 = 53;

/// Where the names of an address come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lookup {
    /// The file `hosts`.
    File,
    /// The name servers.
    Servers,
}

/// The settings of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub(super) servers: Vec<SocketAddr>,
    /// Each question goes to a server by chance.
    pub(super) rotate: bool,
    /// All questions go over TCP.
    pub(super) use_tcp: bool,
    /// How long a server has for its answer, in ms.
    pub(super) timeout: Option<u32>,
    pub(super) lookups: Vec<Lookup>,
}

impl Settings {
    /// The settings of this system now.
    pub(super) fn read() -> Settings {
        let mut s = Settings::empty();
        if cfg!(any(target_os = "macos", windows)) {
            if let Some(system) = ep9_os::dns::servers() {
                for mut server in system.servers {
                    if server.port() == 0 {
                        server.set_port(PORT);
                    }
                    s.add(server);
                }
                for options in &system.options {
                    s.options(options);
                }
            }
        } else {
            let text = |path| std::fs::read(path).unwrap_or_default();
            s.resolv_conf(&String::from_utf8_lossy(&text("/etc/resolv.conf")));
            s.order(
                &String::from_utf8_lossy(&text("/etc/nsswitch.conf")),
                ':',
                " \t",
            );
            for path in ["/etc/netsvc.conf", "/etc/svc.conf"] {
                s.order(&String::from_utf8_lossy(&text(path)), '=', ",");
            }
        }
        if let Some(options) = std::env::var_os("RES_OPTIONS") {
            s.options(&options.to_string_lossy());
        }
        if s.servers.is_empty() {
            s.servers.push((Ipv4Addr::LOCALHOST, PORT).into());
        }
        s
    }

    fn empty() -> Settings {
        Settings {
            servers: Vec::new(),
            rotate: false,
            use_tcp: false,
            timeout: None,
            lookups: vec![Lookup::File, Lookup::Servers],
        }
    }

    /// One more server, if it is a new one that can be asked.
    fn add(&mut self, server: SocketAddr) {
        let is_same = |s: &SocketAddr| s.ip() == server.ip() && s.port() == server.port();
        let is_good = match server {
            SocketAddr::V4(_) => true,
            SocketAddr::V6(a) => {
                // (`fec0::/10` is old, and a link address needs its interface)
                let first = a.ip().segments().first().copied().unwrap_or(0);
                first & 0xffc0 != 0xfec0 && (first & 0xffc0 != 0xfe80 || a.scope_id() != 0)
            }
        };
        if is_good && !self.servers.iter().any(is_same) {
            self.servers.push(server);
        }
    }

    fn resolv_conf(&mut self, text: &str) {
        for line in text.lines().map(str::trim) {
            if line.starts_with(['#', ';']) {
                continue;
            }
            let Some((key, value)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let value = value.split(['#', ';']).next().unwrap_or("").trim();
            // (c-ares has 32 and 512 bytes for them, with a 0 at the end)
            if key.len() > 31 || value.len() > 511 || value.is_empty() {
                continue;
            }
            match key {
                "nameserver" => {
                    for one in value.split([' ', ',']).filter_map(server) {
                        self.add(one);
                    }
                }
                "options" => self.options(value),
                "lookup" | "hostresorder" => self.lookups_of(value, " \t"),
                _ => {}
            }
        }
    }

    /// `timeout:2 rotate`.
    fn options(&mut self, text: &str) {
        for option in text.split([' ', '\t']) {
            let (key, value) = match option.split_once(':') {
                Some((key, value)) => match value.trim().parse::<u32>() {
                    Ok(n) => (key, n),
                    Err(_) => continue,
                },
                None => (option, 0),
            };
            match key.trim() {
                "timeout" | "retrans" if value > 0 => {
                    self.timeout = Some(value.saturating_mul(1000));
                }
                "rotate" => self.rotate = true,
                "use-vc" | "usevc" => self.use_tcp = true,
                // (`attempts`: node sets its own number of them)
                _ => {}
            }
        }
    }

    /// The line `hosts` of a file with the order of the lookups.
    fn order(&mut self, text: &str, sign: char, between: &str) {
        for line in text.lines().map(str::trim) {
            if let Some((key, value)) = line.split_once(sign)
                && key.trim() == "hosts"
            {
                self.lookups_of(value, between);
            }
        }
    }

    fn lookups_of(&mut self, text: &str, between: &str) {
        let mut found = Vec::new();
        for word in text.split(|c| between.contains(c)) {
            let one = match &*word.trim().to_ascii_lowercase() {
                "dns" | "bind" | "bind4" | "bind6" | "resolv" | "resolve" => Lookup::Servers,
                "files" | "file" | "local" | "local4" | "local6" => Lookup::File,
                _ => continue,
            };
            if !found.contains(&one) {
                found.push(one);
            }
        }
        if !found.is_empty() {
            self.lookups = found;
        }
    }
}

/// A server of `/etc/resolv.conf`: `1.2.3.4`, `1.2.3.4:53`, `::1`, `[::1]`, `[::1]:53`, and each of them with the
/// interface of a link address after it: `fe80::1%eth0`.
fn server(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    let (ip, rest) = match text.strip_prefix('[') {
        Some(rest) => rest.split_once(']')?,
        None => {
            let is_v4 = text.find('.').is_some_and(|at| (1..4).contains(&at));
            let end = |c: char| match is_v4 {
                true => !c.is_ascii_digit() && c != '.',
                false => !c.is_ascii_hexdigit() && c != '.' && c != ':',
            };
            text.split_at_checked(text.find(end).unwrap_or(text.len()))?
        }
    };
    let ip: IpAddr = ip.parse().ok()?;
    let (port, interface) = match rest.split_once('%') {
        Some((port, interface)) => (port, Some(interface)),
        None => (rest, None),
    };
    let port = match port.strip_prefix(':') {
        Some(port) if port.bytes().all(|b| b.is_ascii_digit()) => match port.parse().ok()? {
            0 => PORT,
            port => port,
        },
        None if port.is_empty() => PORT,
        _ => return None,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_\\:{}".contains(c);
    if interface.is_some_and(|i| i.is_empty() || !i.chars().all(plain)) {
        return None;
    }
    Some(match ip {
        IpAddr::V4(ip) => (ip, port).into(),
        IpAddr::V6(ip) => {
            let scope = match interface {
                Some(name) if ip.is_unicast_link_local() => interface_number(name),
                _ => 0,
            };
            SocketAddrV6::new(ip, port, 0, scope).into()
        }
    })
}

/// The number of the interface `name`, which can be a number already; 0: there is none.
fn interface_number(name: &str) -> u32 {
    if let Ok(n) = name.parse() {
        return n;
    }
    #[cfg(unix)]
    return ep9_os::socket::interface_index(name);
    #[cfg(not(unix))]
    0
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn servers_have_many_forms() {
        for (text, right) in [
            ("1.2.3.4", Some("1.2.3.4:53")),
            ("1.2.3.4:5300", Some("1.2.3.4:5300")),
            ("[1.2.3.4]:0", Some("1.2.3.4:53")),
            ("::1", Some("[::1]:53")),
            ("[2001:db8::1]:54", Some("[2001:db8::1]:54")),
            ("fe80::1%7", Some("[fe80::1%7]:53")),
            ("2001:db8::1%7", Some("[2001:db8::1]:53")),
            ("::ffff:1.2.3.4", Some("[::ffff:1.2.3.4]:53")),
            ("1.2.3", None),
            ("1.2.3.4:", None),
            ("1.2.3.4:70000", None),
            ("1.2.3.4x", None),
            ("[::1", None),
            ("fe80::1%", None),
            ("name", None),
            ("", None),
        ] {
            assert_eq!(server(text), right.map(|r| r.parse().expect(r)), "{text}");
        }
    }

    #[test]
    fn a_file_of_settings_is_read() {
        let mut s = Settings::empty();
        s.resolv_conf(
            "# nameserver 9.9.9.9\n; no\n  nameserver 1.1.1.1 # one\nnameserver\t8.8.8.8,bad 1.1.1.1\n\
             nameserver fec0::1 fe80::1\nnameserver ::1\nsearch a.b\nnameserverx 7.7.7.7\n\
             options ndots:5 timeout:3 rotate attempts:9 timeout:0 timeout:x\nlookup bind file bind\n",
        );
        let servers = ["1.1.1.1:53", "8.8.8.8:53", "[::1]:53"];
        assert_eq!(s.servers, servers.map(|a| a.parse().expect(a)));
        assert_eq!((s.rotate, s.use_tcp, s.timeout), (true, false, Some(3000)));
        assert_eq!(s.lookups, [Lookup::Servers, Lookup::File]);
        s.order(
            "#hosts: files\npasswd: dns\nhosts: files mdns4_minimal [NOTFOUND=return] dns\n",
            ':',
            " \t",
        );
        assert_eq!(s.lookups, [Lookup::File, Lookup::Servers]);
        s.order("hosts = bind , local4\n", '=', ",");
        assert_eq!(s.lookups, [Lookup::Servers, Lookup::File]);
        s.order("hosts: nis\n", ':', " \t");
        assert_eq!(s.lookups, [Lookup::Servers, Lookup::File]);
    }

    #[test]
    fn the_system_has_settings() {
        assert!(!Settings::read().servers.is_empty());
    }
}
