// Ported for ep9 from ada-url include/ada/scheme.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/scheme-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The scheme type and the special schemes (`scheme.h`, `scheme-inl.h`).
//!
//! ```text
//!  scheme bytes (lower case) --hash--> index h = (2 * len + first byte) & 7
//!                                         |
//!   h:      0      1     2       3     4      5      6       7
//!   list:   http   " "   https   ws    ftp    wss    file    " "     (" " = no scheme)
//!   port:   80     0     443     80    21     443    0       0
//!                                         |
//!  one compare with list[h] (is_special), or a 5-byte key compare (get_special_port,
//!  get_scheme_type); a match gives SchemeType = h
//! ```
//!
//! The values of [`SchemeType`] are ada's and node's: node's JS reads the number (R38 section
//! 4.2). The input is expected in lower case, as ada's callers give it.

/// The type of a URL's scheme: ada `scheme::type` (`include/ada/scheme.h:41-49`). The value is
/// the index of the scheme in the hash table above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SchemeType {
    /// `http` (default port 80).
    Http = 0,
    /// A scheme that is not special (no default port).
    NotSpecial = 1,
    /// `https` (default port 443).
    Https = 2,
    /// `ws` (default port 80).
    Ws = 3,
    /// `ftp` (default port 21).
    Ftp = 4,
    /// `wss` (default port 443).
    Wss = 5,
    /// `file` (no default port).
    File = 6,
}

impl SchemeType {
    /// The type of a hash index; ada `scheme::type(hash_value)` (`scheme-inl.h:121`).
    const fn from_index(h: usize) -> SchemeType {
        match h {
            0 => SchemeType::Http,
            2 => SchemeType::Https,
            3 => SchemeType::Ws,
            4 => SchemeType::Ftp,
            5 => SchemeType::Wss,
            6 => SchemeType::File,
            _ => SchemeType::NotSpecial,
        }
    }
}

/// The special schemes by hash index, `" "` where no scheme hashes: ada
/// `details::is_special_list` (`scheme-inl.h:23-24`).
const IS_SPECIAL_LIST: [&[u8]; 8] = [
    b"http", b" ", b"https", b"ws", b"ftp", b"wss", b"file", b" ",
];

/// The default port by hash index: ada `details::special_ports` (`scheme-inl.h:26`).
const SPECIAL_PORTS: [u16; 8] = [80, 0, 443, 80, 21, 443, 0, 0];

/// The bytes of `sv` as a little-endian integer key: ada `details::make_key`
/// (`scheme-inl.h:30-35`). Only used on the 6 scheme names (at most 5 bytes).
const fn make_key(sv: &[u8]) -> u64 {
    let mut val = 0u64;
    let mut i = 0;
    let mut rest = sv;
    while let [c, tail @ ..] = rest
        && i < 8
    {
        val |= (*c as u64) << (i * 8);
        rest = tail;
        i += 1;
    }
    val
}

/// The keys of the special schemes by hash index, 0 for the 2 sentinels: ada
/// `details::scheme_keys` (`scheme-inl.h:38-47`).
const SCHEME_KEYS: [u64; 8] = [
    make_key(b"http"),
    0,
    make_key(b"https"),
    make_key(b"ws"),
    make_key(b"ftp"),
    make_key(b"wss"),
    make_key(b"file"),
    0,
];

/// Up to the first 5 bytes of `p` (of length `n`, at least 1) as a little-endian key, zero
/// above `n`: ada `details::branchless_load5` (`scheme-inl.h:52-59`). ada reads `p[0]` for the
/// missing bytes and masks them off; this reads only the bytes that are there.
fn branchless_load5(p: &[u8]) -> u64 {
    p.iter()
        .take(5)
        .enumerate()
        .fold(0, |key, (i, &b)| key | (u64::from(b) << (i * 8)))
}

/// The hash index of a non-empty scheme: `(2 * scheme.size() + (unsigned)scheme[0]) & 7`
/// (`scheme-inl.h:90, 98, 115`). Only the low 3 bits count, so the sign of ada's `char` and
/// the width of the sum do not change it.
fn hash_index(scheme: &[u8], first: u8) -> usize {
    scheme
        .len()
        .wrapping_mul(2)
        .wrapping_add(usize::from(first))
        & 7
}

/// Whether `scheme` is special: ada `is_special` (`scheme-inl.h:86-93`).
#[inline]
pub(crate) fn is_special(scheme: &[u8]) -> bool {
    let Some(&first) = scheme.first() else {
        return false;
    };
    // ada: target[0] == scheme[0] && target.substr(1) == scheme.substr(1).
    IS_SPECIAL_LIST.get(hash_index(scheme, first)) == Some(&scheme)
}

/// The default port of a special scheme, 0 otherwise: ada `get_special_port(std::string_view)`
/// (`scheme-inl.h:94-107`).
pub(crate) fn get_special_port(scheme: &[u8]) -> u16 {
    let Some(&first) = scheme.first() else {
        return 0;
    };
    let h = hash_index(scheme, first);
    match (
        IS_SPECIAL_LIST.get(h),
        SCHEME_KEYS.get(h),
        SPECIAL_PORTS.get(h),
    ) {
        (Some(target), Some(&key), Some(&port))
            if scheme.len() == target.len() && branchless_load5(scheme) == key =>
        {
            port
        }
        _ => 0,
    }
}

/// The default port of a scheme type, 0 when it has none: ada
/// `get_special_port(ada::scheme::type)` (`scheme-inl.h:108-110`).
pub(crate) const fn get_special_port_of_type(t: SchemeType) -> u16 {
    match t {
        SchemeType::Http | SchemeType::Ws => 80,
        SchemeType::Https | SchemeType::Wss => 443,
        SchemeType::Ftp => 21,
        SchemeType::NotSpecial | SchemeType::File => 0,
    }
}

/// The type of a scheme, [`SchemeType::NotSpecial`] when it is not special: ada
/// `get_scheme_type` (`scheme-inl.h:111-124`).
pub(crate) fn get_scheme_type(scheme: &[u8]) -> SchemeType {
    let Some(&first) = scheme.first() else {
        return SchemeType::NotSpecial;
    };
    let h = hash_index(scheme, first);
    match (IS_SPECIAL_LIST.get(h), SCHEME_KEYS.get(h)) {
        (Some(target), Some(&key))
            if scheme.len() == target.len() && branchless_load5(scheme) == key =>
        {
            SchemeType::from_index(h)
        }
        _ => SchemeType::NotSpecial,
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The URL Standard's table of special schemes, written out.
    fn reference(scheme: &[u8]) -> (SchemeType, u16) {
        match scheme {
            b"http" => (SchemeType::Http, 80),
            b"https" => (SchemeType::Https, 443),
            b"ws" => (SchemeType::Ws, 80),
            b"wss" => (SchemeType::Wss, 443),
            b"ftp" => (SchemeType::Ftp, 21),
            b"file" => (SchemeType::File, 0),
            _ => (SchemeType::NotSpecial, 0),
        }
    }

    fn check(scheme: &[u8]) {
        let (t, port) = reference(scheme);
        assert_eq!(get_scheme_type(scheme), t, "{scheme:?}");
        assert_eq!(get_special_port(scheme), port, "{scheme:?}");
        assert_eq!(
            is_special(scheme),
            t != SchemeType::NotSpecial,
            "{scheme:?}"
        );
        assert_eq!(get_special_port_of_type(t), port, "{scheme:?}");
    }

    #[test]
    fn values_are_ada_and_node() {
        // ada scheme.h:41-49; node lib/internal/url.js reads the same numbers.
        let all = [
            (SchemeType::Http, 0),
            (SchemeType::NotSpecial, 1),
            (SchemeType::Https, 2),
            (SchemeType::Ws, 3),
            (SchemeType::Ftp, 4),
            (SchemeType::Wss, 5),
            (SchemeType::File, 6),
        ];
        for (t, v) in all {
            assert_eq!(t as u8, v);
            assert_eq!(SchemeType::from_index(usize::from(v)), t);
        }
        assert_eq!(SchemeType::from_index(7), SchemeType::NotSpecial);
        assert_eq!(size_of::<SchemeType>(), 1);
    }

    #[test]
    fn the_six_special_schemes_and_near_misses() {
        for s in [
            &b"http"[..],
            b"https",
            b"ws",
            b"wss",
            b"ftp",
            b"file",
            b"",
            b" ",
            b"htt",
            b"httpx",
            b"https:",
            b"HTTP",
            b"Http",
            b"w",
            b"wsss",
            b"ftps",
            b"files",
            b"fil",
            b"\0",
            b"%",
            b"\x07",
            b"javascript",
            b"blob",
            b"data",
            b"h\x80tp",
            b"\xffttp",
        ] {
            check(s);
        }
    }

    #[test]
    fn hash_puts_each_scheme_at_its_type() {
        for (h, name) in IS_SPECIAL_LIST.iter().enumerate() {
            if *name != b" " {
                assert_eq!(hash_index(name, name[0]), h, "{name:?}");
                assert_eq!(SCHEME_KEYS[h], branchless_load5(name));
            }
        }
    }

    #[test]
    fn every_short_byte_string() {
        // Every scheme of 0, 1 and 2 bytes.
        check(b"");
        for a in 0..=255u8 {
            check(&[a]);
            for b in 0..=255u8 {
                check(&[a, b]);
            }
        }
    }

    #[test]
    fn mutations_of_the_names() {
        // Each name with one byte changed to every value, one byte cut, one byte added.
        for (_, name) in IS_SPECIAL_LIST
            .iter()
            .enumerate()
            .filter(|(_, n)| **n != b" ")
        {
            for i in 0..name.len() {
                for v in 0..=255u8 {
                    let mut s = name.to_vec();
                    s[i] = v;
                    check(&s);
                    let mut s = name.to_vec();
                    s.insert(i, v);
                    check(&s);
                }
                let mut s = name.to_vec();
                s.remove(i);
                check(&s);
            }
            for v in 0..=255u8 {
                let mut s = name.to_vec();
                s.push(v);
                check(&s);
            }
        }
    }
}
