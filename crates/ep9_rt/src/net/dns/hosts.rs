// Copyright (c) the c-ares project and its contributors (MIT: THIRD-PARTY-LICENSE, "c-ares").
//
// Ported for ep9 from c-ares src/lib/ares_hosts_file.c (1.34.9, in Node.js v24.22.1).

//! The file `hosts` of the system, for the names of an address (`dns.reverse`).
//!
//! One machine can have many lines: lines that share an address or a name are one entry (c-ares 1.34,
//! `ares_hosts_file.c`):
//!
//! ```text
//!  127.0.0.1  localhost a  ─┐
//!  ::1        localhost b  ─┴─► 127.0.0.1, ::1  ─  localhost, a, b
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::SystemTime;

/// The most names of an answer: some lists have 200,000 names for one address.
const MOST: usize = 100;
/// The most bytes of a name.
const MAX_NAME: usize = 255;

/// What the file says, and its time.
pub(super) struct Hosts {
    time: Option<SystemTime>,
    /// The entry of each address.
    by_ip: BTreeMap<IpAddr, usize>,
    /// The names of each entry.
    names: Vec<Vec<String>>,
}

/// The path of the file.
fn path() -> Option<PathBuf> {
    #[cfg(windows)]
    return ep9_os::dns::hosts_folder().map(|f| PathBuf::from(f).join("hosts"));
    #[cfg(not(windows))]
    Some(PathBuf::from("/etc/hosts"))
}

/// The names of `ip` in the file, but for the first one of its entry (c-ares gives that as the name of the
/// machine, and node shows the others only). `known` has the file as it was at the last call. `None`: no line has
/// the address.
pub(super) fn names(known: &mut Option<Hosts>, ip: IpAddr) -> Option<Vec<String>> {
    let path = path()?;
    let time = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok());
    if time.is_none() || known.as_ref().is_none_or(|k| k.time != time) {
        *known = None;
        let text = std::fs::read(&path).ok()?;
        *known = Some(Hosts::read(&String::from_utf8_lossy(&text), time));
    }
    known.as_ref()?.names_of(ip)
}

impl Hosts {
    fn read(text: &str, time: Option<SystemTime>) -> Hosts {
        let mut hosts = Hosts {
            time,
            by_ip: BTreeMap::new(),
            names: Vec::new(),
        };
        // The entry of each name, in small letters.
        let mut by_name: BTreeMap<String, usize> = BTreeMap::new();
        for line in text.lines() {
            let mut words = line.split_ascii_whitespace();
            let Some(ip) = words.next().and_then(|w| w.parse::<IpAddr>().ok()) else {
                continue;
            };
            let names: Vec<(&str, String)> = words
                .take_while(|w| !w.starts_with('#'))
                .filter(|w| w.len() <= MAX_NAME && is_host(w))
                .map(|w| (w, w.to_ascii_lowercase()))
                .collect();
            if names.is_empty() {
                continue;
            }
            let of_ip = hosts.by_ip.get(&ip).copied();
            let of_name = || names.iter().find_map(|(_, low)| by_name.get(low).copied());
            let entry = of_ip.or_else(of_name).unwrap_or_else(|| {
                hosts.names.push(Vec::new());
                hosts.names.len() - 1
            });
            hosts.by_ip.insert(ip, entry);
            for (name, low) in names {
                if by_name.contains_key(&low) {
                    continue;
                }
                by_name.insert(low, entry);
                if let Some(list) = hosts.names.get_mut(entry) {
                    list.push(name.to_string());
                }
            }
        }
        hosts
    }

    fn names_of(&self, ip: IpAddr) -> Option<Vec<String>> {
        let names = self.names.get(*self.by_ip.get(&ip)?)?;
        Some(names.iter().skip(1).take(MOST).cloned().collect())
    }
}

fn is_host(name: &str) -> bool {
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._/*".contains(&b))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_one_machine_are_one_entry() {
        let h = Hosts::read(
            "127.0.0.1 localhost a # no\n::1 localhost b\n\n10.0.0.1 one\nx y\n10.0.0.2\n10.0.0.3 b$d c ONE\n\
             10.0.0.1 two one\n",
            None,
        );
        let names = |ip: &str| h.names_of(ip.parse().expect(ip));
        let list = |names: &[&str]| Some(names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(names("127.0.0.1"), list(&["a", "b"]));
        assert_eq!(names("::1"), list(&["a", "b"]));
        assert_eq!(names("10.0.0.1"), list(&["c", "two"]));
        assert_eq!(names("10.0.0.3"), list(&["c", "two"]));
        assert_eq!(names("10.0.0.2"), None);
        assert_eq!(
            Hosts::read("1.1.1.1 only", None).names_of([1, 1, 1, 1].into()),
            list(&[])
        );
        let many: String = (0..300).map(|i| format!("0.0.0.0 h{i}\n")).collect();
        let many = Hosts::read(&many, None).names_of([0; 4].into());
        assert_eq!(many.map(|n| n.len()), Some(100));
    }
}
