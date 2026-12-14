// Ported for ep9 from ada-url include/ada/url_pattern-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_init.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_pattern.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The URLPatternInit record (<https://urlpattern.spec.whatwg.org/#dictdef-urlpatterninit>):
//! ada's `url_pattern_init` (`url_pattern_init.h:39-133`), its `operator==`
//! (`url_pattern-inl.h:24-29`), and "process a URLPatternInit" with its 8 steps
//! (`src/url_pattern.cpp`, the whole file; declared at `url_pattern_init.h:41-100`).
//!
//! ```text
//!  URLPatternInit    9 optional strings: protocol, username, password, hostname, port,
//!                    pathname, search, hash, baseURL ("does not exist" = None)
//!    made by         the constructor string parser (parser.rs), or the caller (a dict)
//!  process(init, type, 8 optional start values) -> a URLPatternInit, or ada's type error
//!    start values    the 8 arguments (None: the field does not exist)
//!    baseURL         parsed (failure: the error); fills each field that init and the fields
//!                    before it in the URL order leave out (process_base_url_string: escaped
//!                    as a pattern string for "pattern")
//!    init's fields   process_protocol .. process_hash: "pattern" keeps the value (a ':' cut
//!                    from the protocol, a '?' from the search, a '#' from the hash); "url"
//!                    canonicalizes it (canonicalize.rs); a relative pathname joins the base's
//! ```
//!
//! The 2 callers: `parse_url_pattern_impl` (`parser.rs`, the type "pattern", no start values)
//! and the match of `mod.rs` (the type "url", 8 empty start values). ada's `operator<<` of
//! `process_type` and `PrintTo` are for logging and gtest only: not ported.
//!
//! **No panic.** ada asserts, after `process_hash` cut one `#`, that the value does not start
//! with `#`; an input `##x` breaks that assert in a development build of ada and gives `#x` in
//! a release build. The port has no assert and gives `#x`.

use super::canonicalize::{
    canonicalize_hash, canonicalize_hostname, canonicalize_opaque_pathname, canonicalize_password,
    canonicalize_pathname, canonicalize_port_with_protocol, canonicalize_protocol,
    canonicalize_search, canonicalize_username, is_absolute_pathname, process_base_url_string,
};
use crate::error::ParseError;
use crate::scheme;

/// A URLPatternInit: ada `url_pattern_init` (`url_pattern_init.h:39-133`). Each string, when it
/// exists, should be UTF-8 (ada: "If present, must be valid UTF-8"); the port keeps bytes
/// (`mod.rs` docs). `None` is a member that does not exist, which differs from the empty
/// string.
#[derive(Clone, Debug, Default)]
pub struct UrlPatternInit {
    /// `protocol`.
    pub protocol: Option<Vec<u8>>,
    /// `username`.
    pub username: Option<Vec<u8>>,
    /// `password`.
    pub password: Option<Vec<u8>>,
    /// `hostname`.
    pub hostname: Option<Vec<u8>>,
    /// `port`.
    pub port: Option<Vec<u8>>,
    /// `pathname`.
    pub pathname: Option<Vec<u8>>,
    /// `search`.
    pub search: Option<Vec<u8>>,
    /// `hash`.
    pub hash: Option<Vec<u8>>,
    /// `baseURL` (ada `base_url`).
    pub base_url: Option<Vec<u8>>,
}

/// The type of a process (<https://urlpattern.spec.whatwg.org/#process-a-urlpatterninit>): ada
/// `url_pattern_init::process_type` (`url_pattern_init.h:42-45`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProcessType {
    /// `url`: the values are canonicalized as URL parts.
    Url,
    /// `pattern`: the values are kept as pattern strings.
    Pattern,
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

impl UrlPatternInit {
    /// <https://urlpattern.spec.whatwg.org/#process-a-urlpatterninit>: ada
    /// `url_pattern_init::process` (`src/url_pattern.cpp:13-267`). `start` holds ada's 8
    /// optional arguments in the URL order (protocol .. hash): the value a field has when
    /// neither `init` nor its base URL sets it.
    pub(crate) fn process(
        init: &UrlPatternInit,
        process_type: ProcessType,
        start: [Option<&[u8]>; 8],
    ) -> Result<UrlPatternInit, ParseError> {
        // Let result be the result of creating a new URLPatternInit; each start value that is
        // not null is set.
        let [
            protocol,
            username,
            password,
            hostname,
            port,
            pathname,
            search,
            hash,
        ] = start.map(|v| v.map(<[u8]>::to_vec));
        let mut result = UrlPatternInit {
            protocol,
            username,
            password,
            hostname,
            port,
            pathname,
            search,
            hash,
            base_url: None,
        };

        // Let baseURL be null. If init["baseURL"] exists, set it to the result of parsing it
        // (a failure throws a TypeError).
        let mut base_url = None;
        if let Some(text) = &init.base_url {
            let url = crate::parse(text, None)?;
            // If init["protocol"] does not exist: the base URL's scheme.
            if init.protocol.is_none() {
                let base_url_protocol = url.get_protocol();
                let base_url_protocol = base_url_protocol
                    .strip_suffix(b":")
                    .unwrap_or(base_url_protocol);
                result.protocol = Some(process_base_url_string(base_url_protocol, process_type));
            }
            let (has_protocol, has_hostname, has_port) = (
                init.protocol.is_some(),
                init.hostname.is_some(),
                init.port.is_some(),
            );
            let authority_unset = !has_protocol && !has_hostname && !has_port;
            // Not "pattern", and none of protocol, hostname, port, username: the username.
            if process_type != ProcessType::Pattern && authority_unset && init.username.is_none() {
                result.username = Some(process_base_url_string(url.get_username(), process_type));
            }
            // Not "pattern", and none of protocol, hostname, port, username, password: the
            // password.
            if process_type != ProcessType::Pattern
                && authority_unset
                && init.username.is_none()
                && init.password.is_none()
            {
                result.password = Some(process_base_url_string(url.get_password(), process_type));
            }
            // Neither protocol nor hostname: the base host (the empty string when null).
            if !has_protocol && !has_hostname {
                result.hostname = Some(process_base_url_string(url.get_hostname(), process_type));
            }
            // None of protocol, hostname, port: the base port, serialized ("" when null); ada
            // does not escape it (digits only).
            if authority_unset {
                result.port = Some(url.get_port().to_vec());
            }
            // None of protocol, hostname, port, pathname: the base path, serialized.
            if authority_unset && init.pathname.is_none() {
                result.pathname = Some(process_base_url_string(url.get_pathname(), process_type));
            }
            // ... and no search: the base query (get_search() carries the "?", which the spec's
            // query does not).
            if authority_unset && init.pathname.is_none() && init.search.is_none() {
                let base_query = url.get_search();
                let base_query = base_query.strip_prefix(b"?").unwrap_or(base_query);
                result.search = Some(process_base_url_string(base_query, process_type));
            }
            // ... and no hash: the base fragment (without the "#").
            if authority_unset
                && init.pathname.is_none()
                && init.search.is_none()
                && init.hash.is_none()
            {
                let base_fragment = url.get_hash();
                let base_fragment = base_fragment.strip_prefix(b"#").unwrap_or(base_fragment);
                result.hash = Some(process_base_url_string(base_fragment, process_type));
            }
            base_url = Some(url);
        }

        // Each member of init that exists: its process step.
        if let Some(value) = &init.protocol {
            result.protocol = Some(Self::process_protocol(value, process_type)?);
        }
        if let Some(value) = &init.username {
            result.username = Some(Self::process_username(value, process_type)?);
        }
        if let Some(value) = &init.password {
            result.password = Some(Self::process_password(value, process_type)?);
        }
        if let Some(value) = &init.hostname {
            result.hostname = Some(Self::process_hostname(value, process_type)?);
        }
        // The port with result["protocol"] ("fake" when it does not exist).
        if let Some(value) = &init.port {
            let protocol = result.protocol.as_deref().unwrap_or(b"fake");
            result.port = Some(Self::process_port(value, protocol, process_type)?);
        }
        if let Some(value) = &init.pathname {
            let mut pathname = value.clone();
            // A base URL whose path is not opaque, and a pathname that is not absolute: the
            // base path up to its last "/", then the pathname. (ada tests that the base path
            // is not opaque, where the spec text says "has an opaque path".)
            if let Some(url) = &base_url
                && !url.has_opaque_path
                && !is_absolute_pathname(&pathname, process_type)
            {
                let mut base_url_path = process_base_url_string(url.get_pathname(), process_type);
                if let Some(slash_index) = base_url_path.iter().rposition(|&c| c == b'/') {
                    base_url_path.truncate(slash_index + 1);
                    base_url_path.extend_from_slice(&pathname);
                    pathname = base_url_path;
                }
            }
            // The pathname with result["protocol"] (the empty string when it does not exist).
            let protocol = result.protocol.as_deref().unwrap_or_default();
            result.pathname = Some(Self::process_pathname(&pathname, protocol, process_type)?);
        }
        if let Some(value) = &init.search {
            result.search = Some(Self::process_search(value, process_type)?);
        }
        if let Some(value) = &init.hash {
            result.hash = Some(Self::process_hash(value, process_type)?);
        }
        Ok(result)
    }

    /// <https://urlpattern.spec.whatwg.org/#process-protocol-for-init>: ada `process_protocol`
    /// (`src/url_pattern.cpp:269-283`): one trailing `:` cut, then kept ("pattern") or
    /// canonicalized ("url").
    fn process_protocol(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        let value = value.strip_suffix(b":").unwrap_or(value);
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_protocol(value),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-username-for-init>: ada `process_username`
    /// (`src/url_pattern.cpp:285-293`).
    fn process_username(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_username(value),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-password-for-init>: ada `process_password`
    /// (`src/url_pattern.cpp:295-303`).
    fn process_password(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_password(value),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-hostname-for-init>: ada `process_hostname`
    /// (`src/url_pattern.cpp:305-314`).
    fn process_hostname(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_hostname(value),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-port-for-init>: ada `process_port`
    /// (`src/url_pattern.cpp:316-325`).
    fn process_port(
        port: &[u8],
        protocol: &[u8],
        process_type: ProcessType,
    ) -> Result<Vec<u8>, ParseError> {
        match process_type {
            ProcessType::Pattern => Ok(port.to_vec()),
            ProcessType::Url => canonicalize_port_with_protocol(port, protocol),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-pathname-for-init>: ada `process_pathname`
    /// (`src/url_pattern.cpp:327-343`): for "url", a special or empty protocol canonicalizes a
    /// pathname, any other an opaque pathname.
    fn process_pathname(
        value: &[u8],
        protocol: &[u8],
        process_type: ProcessType,
    ) -> Result<Vec<u8>, ParseError> {
        if process_type == ProcessType::Pattern {
            return Ok(value.to_vec());
        }
        if protocol.is_empty() || scheme::is_special(protocol) {
            return canonicalize_pathname(value);
        }
        canonicalize_opaque_pathname(value)
    }

    /// <https://urlpattern.spec.whatwg.org/#process-search-for-init>: ada `process_search`
    /// (`src/url_pattern.cpp:345-363`): one leading `?` cut (the value may still start with
    /// one: ada #992), then kept or canonicalized.
    fn process_search(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        let value = value.strip_prefix(b"?").unwrap_or(value);
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_search(value),
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#process-hash-for-init>: ada `process_hash`
    /// (`src/url_pattern.cpp:365-379`): one leading `#` cut (module docs: ada's assert), then
    /// kept or canonicalized.
    fn process_hash(value: &[u8], process_type: ProcessType) -> Result<Vec<u8>, ParseError> {
        let value = value.strip_prefix(b"#").unwrap_or(value);
        match process_type {
            ProcessType::Pattern => Ok(value.to_vec()),
            ProcessType::Url => canonicalize_hash(value),
        }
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
