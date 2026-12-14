// Ported for ep9 from ada-url include/ada/url_pattern-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_init.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The URLPatternInit record (<https://urlpattern.spec.whatwg.org/#dictdef-urlpatterninit>):
//! ada's `url_pattern_init` (`url_pattern_init.h:39-133`) and its `operator==`
//! (`url_pattern-inl.h:24-29`).
//!
//! ```text
//!  URLPatternInit    9 optional strings: protocol, username, password, hostname, port,
//!                    pathname, search, hash, baseURL ("does not exist" = None)
//!    made by         the constructor string parser (parser.rs, U6a), or the caller (a dict)
//!    processed by    process / process_protocol .. process_hash (src/url_pattern.cpp, U6b)
//! ```
//!
//! Phase U6a ports the record, the part the constructor string parser fills. ada's
//! `process_type` and the 9 `process` functions that `url_pattern_init.h` declares
//! (`:41-100`) call the canonicalizers of `canonicalize.rs`, so they come with their bodies
//! (`src/url_pattern.cpp`) in U6b. ada's `operator<<` of `process_type` and `PrintTo` are for
//! logging and gtest only: not ported.

/// A URLPatternInit: ada `url_pattern_init` (`url_pattern_init.h:39-133`). Each string, when it
/// exists, should be UTF-8 (ada: "If present, must be valid UTF-8"); the port keeps bytes
/// (`mod.rs` docs).
#[derive(Clone, Debug, Default)]
pub(crate) struct UrlPatternInit {
    /// `protocol`.
    pub(crate) protocol: Option<Vec<u8>>,
    /// `username`.
    pub(crate) username: Option<Vec<u8>>,
    /// `password`.
    pub(crate) password: Option<Vec<u8>>,
    /// `hostname`.
    pub(crate) hostname: Option<Vec<u8>>,
    /// `port`.
    pub(crate) port: Option<Vec<u8>>,
    /// `pathname`.
    pub(crate) pathname: Option<Vec<u8>>,
    /// `search`.
    pub(crate) search: Option<Vec<u8>>,
    /// `hash`.
    pub(crate) hash: Option<Vec<u8>>,
    /// `baseURL` (ada `base_url`).
    pub(crate) base_url: Option<Vec<u8>>,
}

/// ada `url_pattern_init::operator==` (`url_pattern-inl.h:24-29`): the 8 components are equal.
/// As in ada, `base_url` is not compared.
impl PartialEq for UrlPatternInit {
    fn eq(&self, other: &UrlPatternInit) -> bool {
        self.protocol == other.protocol
            && self.username == other.username
            && self.password == other.password
            && self.hostname == other.hostname
            && self.port == other.port
            && self.search == other.search
            && self.hash == other.hash
            && self.pathname == other.pathname
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ada's `operator==` compares the 8 components and not `base_url`.
    #[test]
    fn equality_leaves_out_the_base_url() {
        let a = UrlPatternInit {
            pathname: Some(b"/a".to_vec()),
            base_url: Some(b"https://example.com".to_vec()),
            ..UrlPatternInit::default()
        };
        let mut b = a.clone();
        b.base_url = None;
        assert_eq!(a, b);
        // "Does not exist" and the empty string differ.
        let mut c = a.clone();
        c.search = Some(Vec::new());
        assert_ne!(a, c);
        for field in 0..8 {
            let mut d = a.clone();
            let slot = match field {
                0 => &mut d.protocol,
                1 => &mut d.username,
                2 => &mut d.password,
                3 => &mut d.hostname,
                4 => &mut d.port,
                5 => &mut d.pathname,
                6 => &mut d.search,
                _ => &mut d.hash,
            };
            *slot = Some(b"x".to_vec());
            assert_ne!(a, d, "field {field}");
        }
    }
}
