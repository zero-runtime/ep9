// Ported for ep9 from ada-url include/ada/url_components.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_components-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_components.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The 8 offsets of a URL into its href buffer: ada `url_components` (`url_components.h`).
//!
//! ```text
//!  https://user:pass@example.com:1234/foo/bar?baz#quux
//!        |     |    |          | ^^^^|       |   |
//!        |     |    |          | |   |       |   `- hash_start
//!        |     |    |          | |   |       `----- search_start
//!        |     |    |          | |   `------------- pathname_start
//!        |     |    |          | `----------------- port (the NUMBER, not an offset)
//!        |     |    |          `------------------- host_end
//!        |     |    `------------------------------ host_start (AT the '@' with credentials)
//!        |     `----------------------------------- username_end
//!        `----------------------------------------- protocol_end (after ':')
//! ```
//!
//! [`OMITTED`] (`u32::MAX`) marks a missing port, search or hash. The order and the meaning are
//! ada's, and node's JS reads the same numbers (R38 section 4.2).

use core::fmt;

use crate::helpers;

/// The value of an offset (or the port) that is not there: ada `url_components::omitted`
/// (`include/ada/url_components.h:44`).
pub const OMITTED: u32 = u32::MAX;

/// The offsets of the parts of a URL in its href, and the port number: ada `url_components`
/// (`include/ada/url_components.h:42-93`). [`Default`] gives ada's initial values: 0 for the 5
/// offsets that are always there, [`OMITTED`] for `port`, `search_start` and `hash_start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UrlComponents {
    /// The end of the scheme: the offset after its `:` (`url_components.h:54`).
    pub protocol_end: u32,
    /// The end of the username (`url_components.h:60`). It starts at 0, not [`OMITTED`], so
    /// the username and password getters need no test.
    pub username_end: u32,
    /// The start of the host (`url_components.h:63`).
    pub host_start: u32,
    /// The end of the host (`url_components.h:66`).
    pub host_end: u32,
    /// The port number, or [`OMITTED`] (`url_components.h:69`).
    pub port: u32,
    /// The start of the pathname (`url_components.h:72`).
    pub pathname_start: u32,
    /// The offset of the `?` of the query, or [`OMITTED`] (`url_components.h:75`).
    pub search_start: u32,
    /// The offset of the `#` of the fragment, or [`OMITTED`] (`url_components.h:78`).
    pub hash_start: u32,
}

impl Default for UrlComponents {
    fn default() -> UrlComponents {
        UrlComponents {
            protocol_end: 0,
            username_end: 0,
            host_start: 0,
            host_end: 0,
            port: OMITTED,
            pathname_start: 0,
            search_start: OMITTED,
            hash_start: OMITTED,
        }
    }
}

impl UrlComponents {
    /// Whether the offsets ascend and the port fits in 16 bits: ada
    /// `url_components::check_offset_consistency` (`include/ada/url_components-inl.h:14-83`).
    /// `Url::validate()` (phase U1b) adds the buffer checks.
    pub(crate) fn check_offset_consistency(&self) -> bool {
        // ada: "These conditions can be made more strict."
        if self.protocol_end == OMITTED {
            return false;
        }
        let mut index = self.protocol_end;

        if self.username_end == OMITTED || self.username_end < index {
            return false;
        }
        index = self.username_end;

        if self.host_start == OMITTED || self.host_start < index {
            return false;
        }
        index = self.host_start;

        if self.port != OMITTED {
            if self.port > 0xffff {
                return false;
            }
            let port_length = helpers::fast_digit_count(self.port) + 1;
            // ada: `if (index + port_length < index) return false;` (a uint32_t wrap).
            let Some(after_port) = index.checked_add(port_length) else {
                return false;
            };
            index = after_port;
        }

        if self.pathname_start == OMITTED || self.pathname_start < index {
            return false;
        }
        index = self.pathname_start;

        if self.search_start != OMITTED {
            if self.search_start < index {
                return false;
            }
            index = self.search_start;
        }

        if self.hash_start != OMITTED && self.hash_start < index {
            return false;
        }

        true
    }
}

/// ada `url_components::to_string` (`src/url_components.cpp:9-48`): a JSON-like text of the 8
/// numbers, each as a quoted decimal string, for debugging.
impl fmt::Display for UrlComponents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut answer = Vec::new();
        answer.extend_from_slice(b"{\n");
        let fields = [
            ("protocol_end", self.protocol_end),
            ("username_end", self.username_end),
            ("host_start", self.host_start),
            ("host_end", self.host_end),
            ("port", self.port),
            ("pathname_start", self.pathname_start),
            ("search_start", self.search_start),
            ("hash_start", self.hash_start),
        ];
        for (name, value) in fields {
            answer.extend_from_slice(b"\t\"");
            answer.extend_from_slice(name.as_bytes());
            answer.extend_from_slice(b"\":\"");
            helpers::encode_json(value.to_string().as_bytes(), &mut answer);
            answer.extend_from_slice(b"\",\n");
        }
        answer.extend_from_slice(b"\n}");
        // Every byte is ASCII (names, digits, punctuation).
        f.write_str(&String::from_utf8_lossy(&answer))
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// The offsets of the diagram's URL `https://user:pass@example.com:1234/foo/bar?baz#quux`.
    fn diagram() -> UrlComponents {
        UrlComponents {
            protocol_end: 6,
            username_end: 12,
            host_start: 17,
            host_end: 29,
            port: 1234,
            pathname_start: 34,
            search_start: 42,
            hash_start: 46,
        }
    }

    #[test]
    fn default_is_ada_initial_values() {
        let c = UrlComponents::default();
        assert_eq!(
            [
                c.protocol_end,
                c.username_end,
                c.host_start,
                c.host_end,
                c.pathname_start
            ],
            [0; 5]
        );
        assert_eq!([c.port, c.search_start, c.hash_start], [OMITTED; 3]);
        assert_eq!(OMITTED, 0xFFFF_FFFF);
        assert!(c.check_offset_consistency());
        assert_eq!(size_of::<UrlComponents>(), 32);
    }

    #[test]
    fn diagram_offsets_are_consistent() {
        let href = b"https://user:pass@example.com:1234/foo/bar?baz#quux";
        let c = diagram();
        assert_eq!(href[c.protocol_end as usize - 1], b':');
        assert_eq!(href[c.host_start as usize], b'@');
        assert_eq!(href[c.host_end as usize], b':');
        assert_eq!(href[c.pathname_start as usize], b'/');
        assert_eq!(href[c.search_start as usize], b'?');
        assert_eq!(href[c.hash_start as usize], b'#');
        assert!(c.check_offset_consistency());
    }

    #[test]
    fn each_rule_rejects() {
        let base = diagram();
        type Change = fn(&mut UrlComponents);
        let cases: [(&str, Change); 12] = [
            ("protocol_end omitted", |c| c.protocol_end = OMITTED),
            ("username_end omitted", |c| c.username_end = OMITTED),
            ("username_end < protocol_end", |c| c.username_end = 5),
            ("host_start omitted", |c| c.host_start = OMITTED),
            ("host_start < username_end", |c| c.host_start = 11),
            ("port > 0xffff", |c| c.port = 0x1_0000),
            ("pathname_start omitted", |c| c.pathname_start = OMITTED),
            // host_start 17 + 4 digits + ':' = 22: a pathname_start of 21 is too early.
            ("pathname_start inside the port", |c| {
                c.host_end = 17;
                c.pathname_start = 21;
            }),
            ("search_start < pathname_start", |c| c.search_start = 33),
            ("hash_start < search_start", |c| c.hash_start = 41),
            ("hash_start < pathname_start, no search", |c| {
                c.search_start = OMITTED;
                c.hash_start = 33;
            }),
            ("port length wraps u32", |c| {
                c.host_start = u32::MAX - 2;
                c.port = 80;
                c.pathname_start = u32::MAX - 1;
                c.username_end = 12;
            }),
        ];
        for (what, change) in cases {
            let mut c = base;
            change(&mut c);
            assert!(!c.check_offset_consistency(), "{what}");
        }
        // The edges that pass: pathname_start right after the port digits, equal offsets,
        // port 0 and 65535.
        let mut c = base;
        c.host_end = 17;
        c.pathname_start = 22;
        assert!(c.check_offset_consistency());
        let mut c = base;
        c.port = 0xffff;
        c.pathname_start = 23;
        assert!(c.check_offset_consistency());
        c.port = 0;
        c.pathname_start = 19;
        c.search_start = 19;
        c.hash_start = 19;
        assert!(c.check_offset_consistency());
        let c = UrlComponents {
            protocol_end: 5,
            username_end: 5,
            host_start: 5,
            host_end: 5,
            port: OMITTED,
            pathname_start: 5,
            search_start: OMITTED,
            hash_start: 5,
        };
        assert!(c.check_offset_consistency());
    }

    #[test]
    fn to_string_is_ada_text() {
        let text = "{\n\t\"protocol_end\":\"6\",\n\t\"username_end\":\"12\",\n\
                    \t\"host_start\":\"17\",\n\t\"host_end\":\"29\",\n\t\"port\":\"1234\",\n\
                    \t\"pathname_start\":\"34\",\n\t\"search_start\":\"42\",\n\
                    \t\"hash_start\":\"46\",\n\n}";
        assert_eq!(diagram().to_string(), text);
        let omitted = UrlComponents::default().to_string();
        assert!(
            omitted.contains("\t\"port\":\"4294967295\",\n"),
            "{omitted}"
        );
    }
}
