// Ported for ep9 from ada-url src/url_aggregator.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The setters and the origin of the URL type: ada's `url_aggregator::set_protocol`,
//! `set_username`, `set_password`, `set_port`, `set_pathname`, `set_search`, `set_hash`,
//! `set_href`, `set_host_or_hostname`, `set_host`, `set_hostname` and `get_origin`
//! (`url_aggregator.cpp:223-545, 685-920`; R38 phase U3). The edits they call are in `url.rs`
//! (U1b), the host parser in `host.rs` (U1b).
//!
//! ```text
//!  set_x(input)                         the public form: a new Flow (R38 rules P-1, P-3)
//!   └─ set_x_in(input, flow)            the body; the tests give a flow with a small bound
//!       guard        (opaque path, file with credentials, ...)  -> false, no change
//!       snapshot     a copy of the URL when the setter can pass the length limit (ada
//!                    needs_rollback_snapshot) or the hard bound of the offsets (Flow::may_pass)
//!       edits        update_base_*, parse_path, parse_host, parse_port, ... (url.rs, host.rs)
//!       check_url_size  with a snapshot: an href longer than max_len, or a broken flow
//!                    -> the snapshot is put back, false
//! ```
//!
//! **Rule P-2.** ada keeps a setter's result in the `bool` it returns and, inside, in the URL's
//! `is_valid` flag. 4 lines here write that flag: `set_port` resets it after a failed
//! `parse_port` (`:361`); `set_host_or_hostname` saves it (`:701`), puts it back after a failed
//! `parse_host` when there is no snapshot (`:729`), and sets it after the port of `host:port`
//! (`:801`, an out-of-range port is ignored). Here `parse_port` and `parse_host` return
//! `Result` and change nothing on `Err`, and a `Url` has no flag, so the 4 lines have no code;
//! each is named in a comment where it was. A setter that returns false leaves the URL as it
//! was (the tests check the URL against its clone).
//!
//! **Rule P-3.** The limit of ada's global `get_max_input_length()` is the URL's `max_len`: the
//! snapshot test and the check at the end of each setter read it (the 9 limit lines of these
//! functions, each named in a comment; the 10th, `:220`, is `needs_rollback_snapshot` in
//! `url.rs`). The snapshot is also taken when the setter can pass the hard bound of the `u32`
//! offsets, so a broken flow (an offset past the bound) always has one to put back. After an
//! edit that can break the flow, the flow is checked before the next getter: the offsets of a
//! broken flow can be out of order.
//!
//! The C++ forms and their Rust forms:
//!
//! ```text
//!  std::optional<url_aggregator> saved_url       Option<Url> (a clone)
//!  *this = std::move(*saved_url)                 *self = saved
//!  helpers::overlaps(input, buffer) -> a copy    cannot happen: &mut self and &[u8] do not alias
//!  ada::parse<url_aggregator>(input) (set_href,  parser::parse_url_impl with self.max_len (the
//!  get_origin; the global limit)                 limit this URL was parsed with)
//!  std::string view(input); view.append(":")     a Vec<u8>
//!  ADA_ASSERT_TRUE(validate()), ada_log          debug_assert!; no logging
//! ```

use std::borrow::Cow;

use crate::character_sets;
use crate::checkers;
use crate::helpers;
use crate::parser;
use crate::scheme::SchemeType;
use crate::unicode;
use crate::url::{Flow, Url, ix};

// The 2 pieces of the snapshot (rule P-3) that every setter shares.
impl Url {
    /// A copy of the URL when the setter (with `input_len` bytes of input) can pass the length
    /// limit: ada's `if (needs_rollback_snapshot(n)) saved_url = *this;`, and the hard bound
    /// of the offsets (R38 rule P-3, [`Flow::may_pass`]).
    fn snapshot(&self, input_len: usize, flow: &Flow) -> Option<Url> {
        (self.needs_rollback_snapshot(input_len) || flow.may_pass(self.buffer.len(), input_len))
            .then(|| self.clone())
    }

    /// The end of a setter that may pass the limit: ada's `check_url_size` (the lambda of
    /// `set_host_or_hostname`, `:749-755`; P-3: ada :750; the other setters write the same 2
    /// lines). With a snapshot, an href longer than `max_len` or a broken flow (rule P-3) puts
    /// the snapshot back and gives false. Else true (false for a broken flow, which always has
    /// a snapshot).
    fn check_url_size(&mut self, saved: Option<Url>, flow: &Flow) -> bool {
        // P-3: a broken flow has a snapshot (the setter took it on Flow::may_pass).
        debug_assert!(
            !flow.too_long || saved.is_some(),
            "P-3: a broken flow and no snapshot:\n{}",
            self.to_diagram()
        );
        match saved {
            Some(saved) if flow.too_long || self.buffer.len() as u64 > u64::from(self.max_len) => {
                *self = saved;
                false
            }
            _ => !flow.too_long,
        }
    }
}

// The setters of the URL Standard (the API of R38 section 4.5).
impl Url {
    /// Parses `input` as a new URL and, when it parses, makes this URL that URL; returns
    /// whether it parsed (the `href` setter of the URL Standard; the `URL` class throws on
    /// false). ada `set_href` (`url_aggregator.cpp:527-545`). The new URL is parsed with the
    /// limit of this one ([`Url::max_input_length`]), which it keeps.
    ///
    /// ```
    /// let mut url = ep9_url::parse(b"https://example.com/a", None).unwrap();
    /// assert!(url.set_href(b"wss://example.org/chat?x"));
    /// assert_eq!(url.href(), "wss://example.org/chat?x");
    /// assert!(!url.set_href(b"no scheme"));
    /// assert_eq!(url.href(), "wss://example.org/chat?x");
    /// ```
    pub fn set_href(&mut self, input: &[u8]) -> bool {
        self.set_href_in(input, Flow::new())
    }

    /// [`Url::set_href`] with the flow of the parse given (the tests of rule P-3 give a small
    /// hard bound).
    pub(crate) fn set_href_in(&mut self, input: &[u8], flow: Flow) -> bool {
        // ada: ada::parse<url_aggregator>(input), with the global limit.
        match parser::parse_url_with_flow::<true>(input, None, self.max_len, flow) {
            Ok(out) => {
                // The parser checks the limit on the input and on the href; ada checks again
                // here ("defense-in-depth", :534-538; P-3: ada :536).
                if out.buffer.len() as u64 > u64::from(self.max_len) {
                    return false;
                }
                *self = out;
                true
            }
            Err(_) => false,
        }
    }

    /// Sets the scheme (the `protocol` setter of the URL Standard: the scheme state with a
    /// state override): ada `set_protocol` (`url_aggregator.cpp:223-257`). Tabs and newlines
    /// are removed; an empty input changes nothing and gives true; the scheme ends at the
    /// first byte that is not a letter, a digit, `+`, `-` or `.`, and that byte must be `:` or
    /// the end of the input (the rest is ignored). False, with no change, for any other byte
    /// there, for a scheme that does not start with a letter, a
    /// change from special to not special or back, `file` with credentials or a port, a
    /// `file` URL with an empty host, and an href past the limit.
    pub fn set_protocol(&mut self, input: &[u8]) -> bool {
        self.set_protocol_in(input, &mut Flow::new())
    }

    /// [`Url::set_protocol`] with the flow of the caller.
    pub(crate) fn set_protocol_in(&mut self, input: &[u8], flow: &mut Flow) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        let mut view = input.to_vec();
        helpers::remove_ascii_tab_or_newline(&mut view);
        let Some(&first) = view.first() else {
            return true;
        };

        // Schemes should start with alpha values.
        if !checkers::is_alpha(first) {
            return false;
        }

        view.push(b':');

        let pointer = view
            .iter()
            .position(|&c| !unicode::is_alnum_plus(c))
            .unwrap_or(view.len());

        if view.get(pointer) == Some(&b':') {
            let saved = self.snapshot(view.len(), flow);
            let result = self
                .parse_scheme_with_colon::<true>(view.get(..=pointer).unwrap_or_default(), flow);
            // P-3: ada :250 (only when the scheme changed).
            if result && !self.check_url_size(saved, flow) {
                return false;
            }
            debug_assert!(self.validate(), "{}", self.to_diagram());
            return result;
        }
        false
    }

    /// Sets the username, percent-encoded with the userinfo set (the `username` setter of the
    /// URL Standard): ada `set_username` (`url_aggregator.cpp:259-288`). False, with no
    /// change, when the URL cannot have credentials (no host, an empty host, or `file`) and
    /// for an href past the limit.
    pub fn set_username(&mut self, input: &[u8]) -> bool {
        self.set_username_in(input, &mut Flow::new())
    }

    /// [`Url::set_username`] with the flow of the caller.
    pub(crate) fn set_username_in(&mut self, input: &[u8], flow: &mut Flow) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if self.cannot_have_credentials_or_port() {
            return false;
        }
        let saved = self.snapshot(input.len(), flow);
        let idx = unicode::percent_encode_index(input, &character_sets::USERINFO_PERCENT_ENCODE);
        if idx == input.len() {
            self.update_base_username(input, flow);
        } else {
            // A new buffer only when a byte needs it.
            let encoded =
                unicode::percent_encode_from(input, &character_sets::USERINFO_PERCENT_ENCODE, idx);
            self.update_base_username(&encoded, flow);
        }
        // P-3: ada :282.
        if !self.check_url_size(saved, flow) {
            return false;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
        true
    }

    /// Sets the password, percent-encoded with the userinfo set (the `password` setter of the
    /// URL Standard; an empty input removes it): ada `set_password`
    /// (`url_aggregator.cpp:290-319`). False, with no change, when the URL cannot have
    /// credentials and for an href past the limit.
    pub fn set_password(&mut self, input: &[u8]) -> bool {
        self.set_password_in(input, &mut Flow::new())
    }

    /// [`Url::set_password`] with the flow of the caller.
    pub(crate) fn set_password_in(&mut self, input: &[u8], flow: &mut Flow) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if self.cannot_have_credentials_or_port() {
            return false;
        }
        let saved = self.snapshot(input.len(), flow);
        let idx = unicode::percent_encode_index(input, &character_sets::USERINFO_PERCENT_ENCODE);
        if idx == input.len() {
            self.update_base_password(input, flow);
        } else {
            // A new buffer only when a byte needs it.
            let encoded =
                unicode::percent_encode_from(input, &character_sets::USERINFO_PERCENT_ENCODE, idx);
            self.update_base_password(&encoded, flow);
        }
        // P-3: ada :313.
        if !self.check_url_size(saved, flow) {
            return false;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
        true
    }

    /// Sets the port from the digits at the start of `input` (the `port` setter of the URL
    /// Standard; an empty input removes the port, a scheme's default port is removed): ada
    /// `set_port` (`url_aggregator.cpp:321-370`). Tabs and newlines are removed first; input
    /// that is empty after that changes nothing and gives true. False, with no change, when
    /// the URL cannot have a port, when the input does not start with a digit, for a number
    /// above 65535, and for an href past the limit.
    pub fn set_port(&mut self, input: &[u8]) -> bool {
        self.set_port_in(input, &mut Flow::new())
    }

    /// [`Url::set_port`] with the flow of the caller.
    pub(crate) fn set_port_in(&mut self, input: &[u8], flow: &mut Flow) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if self.cannot_have_credentials_or_port() {
            return false;
        }

        if input.is_empty() {
            self.clear_port_in(flow);
            return true;
        }

        let mut trimmed = input.to_vec();
        helpers::remove_ascii_tab_or_newline(&mut trimmed);

        // Input should not start with a non-digit character.
        let Some(&first) = trimmed.first() else {
            return true;
        };
        if !unicode::is_ascii_digit(first) {
            return false;
        }

        // The digits at the start.
        let digit_count = trimmed
            .iter()
            .take_while(|&&c| unicode::is_ascii_digit(c))
            .count();
        let digits_to_parse = trimmed.get(..digit_count).unwrap_or_default();

        // ada: parse_port changes the buffer only for digits in range, so an invalid port
        // needs no rollback; a valid one adds a few bytes.
        let saved = self.snapshot(digits_to_parse.len(), flow);
        if self.parse_port(digits_to_parse, false, flow).is_err() {
            // P-2: ada `if (!is_valid) { is_valid = true; return false; }`, the reset of the
            // flag (:361): Err changed nothing, and a Url has no flag to reset.
            debug_assert!(self.validate(), "{}", self.to_diagram());
            return false;
        }
        // P-3: ada :365.
        if !self.check_url_size(saved, flow) {
            return false;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
        true
    }

    /// Replaces the path (the `pathname` setter of the URL Standard: the path start state with
    /// a state override): ada `set_pathname` (`url_aggregator.cpp:372-404`). False, with no
    /// change, for a URL with an opaque path and for an href past the limit.
    pub fn set_pathname(&mut self, input: &[u8]) -> bool {
        self.set_pathname_in(input, &mut Flow::new())
    }

    /// [`Url::set_pathname`] with the flow of the caller.
    pub(crate) fn set_pathname_in(&mut self, input: &[u8], flow: &mut Flow) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if self.has_opaque_path {
            return false;
        }
        let saved = self.snapshot(input.len(), flow);
        self.clear_pathname(flow);
        self.parse_path(input, flow);
        self.insert_dash_dot_if_needed(flow);
        // P-3: ada :398.
        if !self.check_url_size(saved, flow) {
            return false;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
        true
    }

    /// The "/." of `set_pathname` (`url_aggregator.cpp:388-397`): a path that starts with
    /// `//` in a URL with no authority needs `/.` before it, or the href would parse with the
    /// path's first segment as the host (`parse_path` adds none when it appends a plain path
    /// at the end of the buffer). P-3: on a broken flow no getter is read; the insert moves 3 offsets, and each
    /// move is checked before it (`Flow::fits`; ada adds 2 with no check): when one does not
    /// fit, the flow breaks and the URL stays as it was.
    pub(crate) fn insert_dash_dot_if_needed(&mut self, flow: &mut Flow) {
        if flow.too_long
            || !self.get_pathname().starts_with(b"//")
            || self.has_authority()
            || self.has_dash_dot()
        {
            return;
        }
        let c = self.components;
        if flow.fits(&[c.pathname_start, c.search_start, c.hash_start], 2) {
            self.insert_at(ix(c.pathname_start), b"/.");
            self.shift_from_pathname(2, flow);
        }
    }

    /// Replaces the query (the `search` setter of the URL Standard): ada `set_search`
    /// (`url_aggregator.cpp:447-486`). An empty input removes the query (and the trailing
    /// spaces of an opaque path that end the href then); a leading `?` is dropped; tabs and
    /// newlines are removed; the rest is percent-encoded with the query set (the special-query
    /// set for a special URL). An href past the limit leaves the URL as it was.
    pub fn set_search(&mut self, input: &[u8]) {
        self.set_search_in(input, &mut Flow::new());
    }

    /// [`Url::set_search`] with the flow of the caller.
    pub(crate) fn set_search_in(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if input.is_empty() {
            self.clear_search_in(flow);
            self.strip_trailing_spaces_from_opaque_path(flow);
            return;
        }

        let stripped = input.strip_prefix(b"?").unwrap_or(input);
        // No tab or newline (the common case): no copy.
        let effective: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(stripped) {
            let mut cleaned = stripped.to_vec();
            helpers::remove_ascii_tab_or_newline(&mut cleaned);
            Cow::Owned(cleaned)
        } else {
            Cow::Borrowed(stripped)
        };

        let query_percent_encode_set = if self.is_special() {
            &character_sets::SPECIAL_QUERY_PERCENT_ENCODE
        } else {
            &character_sets::QUERY_PERCENT_ENCODE
        };

        let saved = self.snapshot(effective.len(), flow);
        self.update_base_search_encoded(&effective, query_percent_encode_set, flow);
        // P-3: ada :481.
        if !self.check_url_size(saved, flow) {
            return;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
    }

    /// Replaces the fragment (the `hash` setter of the URL Standard): ada `set_hash`
    /// (`url_aggregator.cpp:488-525`). An empty input removes the fragment (and the trailing
    /// spaces of an opaque path that end the href then); a leading `#` is dropped; tabs and
    /// newlines are removed; the rest is percent-encoded with the fragment set. An href past
    /// the limit leaves the URL as it was.
    pub fn set_hash(&mut self, input: &[u8]) {
        self.set_hash_in(input, &mut Flow::new());
    }

    /// [`Url::set_hash`] with the flow of the caller.
    pub(crate) fn set_hash_in(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if input.is_empty() {
            // ada: buffer.resize(hash_start) and hash_start = omitted, when there is a hash.
            self.clear_hash_in(flow);
            self.strip_trailing_spaces_from_opaque_path(flow);
            return;
        }

        let stripped = input.strip_prefix(b"#").unwrap_or(input);
        // No tab or newline (the common case): no copy.
        let effective: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(stripped) {
            let mut cleaned = stripped.to_vec();
            helpers::remove_ascii_tab_or_newline(&mut cleaned);
            Cow::Owned(cleaned)
        } else {
            Cow::Borrowed(stripped)
        };
        let saved = self.snapshot(effective.len(), flow);
        self.update_unencoded_base_hash(&effective, flow);
        // P-3: ada :520.
        if !self.check_url_size(saved, flow) {
            return;
        }
        debug_assert!(self.validate(), "{}", self.to_diagram());
    }

    /// Sets the host and, after a `:`, the port (the `host` setter of the URL Standard): ada
    /// `set_host` (`url_aggregator.cpp:875-883`), that is `set_host_or_hostname<false>`. The
    /// input ends at the first `#`; tabs and newlines are removed. False, with no change, for
    /// a URL with an opaque path, a host that does not parse, an empty host where the URL
    /// needs one, and an href past the limit. A port that does not parse is ignored.
    pub fn set_host(&mut self, input: &[u8]) -> bool {
        self.set_host_or_hostname::<false>(input, &mut Flow::new())
    }

    /// Sets the host (the `hostname` setter of the URL Standard; a `:` outside `[...]` fails):
    /// ada `set_hostname` (`url_aggregator.cpp:885-893`), that is
    /// `set_host_or_hostname<true>`. Otherwise as [`Url::set_host`].
    pub fn set_hostname(&mut self, input: &[u8]) -> bool {
        self.set_host_or_hostname::<true>(input, &mut Flow::new())
    }

    /// Whether the host setters take a snapshot of the URL for `input` (rule P-3): ada's test
    /// in `set_host_or_hostname` (`:707-718`): `needs_rollback_snapshot`, or a byte at or above
    /// 0x80 before the first `#` (domain to ASCII can grow a host by more than 3 bytes per
    /// input byte: U+337F, 3 bytes, becomes the 17-byte label `xn--6oqv20b1zgzxr`); and the
    /// hard bound of the offsets ([`Flow::may_pass`]).
    pub(crate) fn host_setter_needs_snapshot(&self, input: &[u8], flow: &Flow) -> bool {
        if self.needs_rollback_snapshot(input.len())
            || flow.may_pass(self.buffer.len(), input.len())
        {
            return true;
        }
        let host_end = input.iter().position(|&c| c == b'#').unwrap_or(input.len());
        input
            .get(..host_end)
            .unwrap_or_default()
            .iter()
            .any(|&c| c >= 0x80)
    }

    /// The host and hostname setters: ada `set_host_or_hostname<override_hostname>`
    /// (`url_aggregator.cpp:685-873`), the host state, the hostname state and the file host
    /// state of the URL Standard with a state override.
    ///
    /// ```text
    ///  opaque path -> false
    ///  input up to '#', tabs and newlines out
    ///  not file: cut at the first ':', '/', '?' (and '\' if special) outside "[...]"
    ///    ':'    hostname setter or empty host -> false; parse_host; a "/." goes;
    ///           the digits after ':' set the port (out of range: ignored)
    ///    else   empty: special, credentials or a port -> false; else clear the host (or
    ///           add "//" and drop a "/."); else parse_host; a "/." goes
    ///  file:    cut at '/', '\' or '?'; empty -> clear the host; else parse_host,
    ///           "localhost" -> clear the host
    ///  a failed parse_host -> the snapshot back (none: no change), false
    /// ```
    pub(crate) fn set_host_or_hostname<const OVERRIDE_HOSTNAME: bool>(
        &mut self,
        input: &[u8],
        flow: &mut Flow,
    ) -> bool {
        debug_assert!(self.validate(), "{}", self.to_diagram());
        if self.has_opaque_path {
            return false;
        }

        // parse_host changes nothing on failure, so the snapshot is for the limit only.
        // P-2: ada saves the flag here, `const bool was_valid = is_valid;` (:701), to put it
        // back after a failed parse_host (:729): a Url has no flag, so no copy.
        let saved = self
            .host_setter_needs_snapshot(input, flow)
            .then(|| self.clone());

        let host_end_pos = input.iter().position(|&c| c == b'#');
        let host_input = host_end_pos.map_or(input, |end| input.get(..end).unwrap_or(input));
        // No tab or newline (the common case): no copy.
        let new_host: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(host_input) {
            let mut host_buf = host_input.to_vec();
            helpers::remove_ascii_tab_or_newline(&mut host_buf);
            Cow::Owned(host_buf)
        } else {
            Cow::Borrowed(host_input)
        };
        let new_host: &[u8] = &new_host;

        // If url's scheme is "file", then set state to file host state, instead of host
        // state.
        if self.scheme_type != SchemeType::File {
            let mut host_view = new_host;
            let (location, found_colon) =
                helpers::get_host_delimiter_location(self.is_special(), &mut host_view);

            // Otherwise, if c is U+003A (:) and insideBrackets is false, then:
            if found_colon {
                // If buffer is the empty string, host-missing validation error, return
                // failure.
                let host_buffer = host_view.get(..location).unwrap_or(host_view);
                if host_buffer.is_empty() {
                    return false;
                }

                // If state override is given and state override is hostname state, then
                // return failure.
                if OVERRIDE_HOSTNAME {
                    return false;
                }

                // Let host be the result of host parsing buffer with url is not special.
                if self.parse_host(host_buffer, flow).is_err() {
                    self.restore_on_failure(saved);
                    return false;
                }
                if flow.too_long {
                    // P-3: no getter on a broken flow; the snapshot goes back.
                    return self.check_url_size(saved, flow);
                }
                if self.has_dash_dot() {
                    // The URL now has a host, so the "/." that guarded a leading "//" path
                    // goes, before the port is put at host_end.
                    self.delete_dash_dot(flow);
                }

                // Set url's host to host, buffer to the empty string, and state to port
                // state. Not set_port: its limit check covers the port only.
                let port_buffer = new_host.get(location + 1..).unwrap_or_default();
                let digit_count = port_buffer
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                let digits = port_buffer.get(..digit_count).unwrap_or_default();
                if !digits.is_empty() && !flow.too_long && !self.cannot_have_credentials_or_port() {
                    // P-2: ada `parse_port(digits);` and `is_valid = true;` (:801): an
                    // out-of-range port is ignored. Err changed nothing; there is no flag.
                    let _ = self.parse_port(digits, false, flow);
                }
                return self.check_url_size(saved, flow);
            }

            // Otherwise, if one of the following is true: c is the EOF code point, U+002F (/),
            // U+003F (?), or U+0023 (#); url is special and c is U+005C (\).

            // If url is special and host_view is the empty string, host-missing validation
            // error, return failure.
            if host_view.is_empty() && self.is_special() {
                return false;
            }

            // Otherwise, if state override is given, host_view is the empty string, and either
            // url includes credentials or url's port is non-null, then return failure.
            if host_view.is_empty() && (self.has_credentials() || self.has_port()) {
                return false;
            }

            // Let host be the result of host parsing host_view with url is not special.
            if host_view.is_empty() && !self.is_special() {
                if self.has_hostname() {
                    self.clear_hostname(flow);
                } else if self.has_dash_dot() {
                    // P-3: with no room for the "//", the "/." stays too.
                    if self.add_authority_slashes_if_needed(flow) {
                        self.delete_dash_dot(flow);
                    }
                } else {
                    // No authority yet (as in "foo:/bar"): an empty host still gives it an
                    // empty authority.
                    self.add_authority_slashes_if_needed(flow);
                }
                return self.check_url_size(saved, flow);
            }

            if self.parse_host(host_view, flow).is_err() {
                self.restore_on_failure(saved);
                return false;
            }
            // The "/." goes (P-3: no getter on a broken flow).
            if !flow.too_long && self.has_dash_dot() {
                self.delete_dash_dot(flow);
            }
            return self.check_url_size(saved, flow);
        }

        // The file host state: the host ends at '/', '\' or '?'.
        let location = new_host
            .iter()
            .position(|&c| matches!(c, b'/' | b'\\' | b'?'));
        let new_host = location.map_or(new_host, |end| new_host.get(..end).unwrap_or(new_host));

        if new_host.is_empty() {
            // Set url's host to the empty string.
            self.clear_hostname(flow);
        } else {
            // Let host be the result of host parsing buffer with url is not special.
            if self.parse_host(new_host, flow).is_err() {
                self.restore_on_failure(saved);
                return false;
            }

            // If host is "localhost", then set host to the empty string (P-3: no getter on a
            // broken flow).
            let c = self.components;
            if !flow.too_long
                && helpers::substring(&self.buffer, ix(c.host_start), ix(c.host_end))
                    == b"localhost"
            {
                self.clear_hostname(flow);
            }
        }
        let kept = self.check_url_size(saved, flow);
        debug_assert!(self.validate(), "{}", self.to_diagram());
        kept
    }

    /// After a failed `parse_host`: ada's `restore_on_failure` (the lambda of
    /// `set_host_or_hostname`, `:723-731`). The snapshot, when there is one, goes back
    /// (`parse_host` changed nothing, so the URL is the same either way).
    fn restore_on_failure(&mut self, saved: Option<Url>) {
        if let Some(saved) = saved {
            *self = saved;
        }
        // P-2: ada's else branch, `is_valid = was_valid;` (:729), puts back the flag that
        // parse_host cleared; a Url has no flag.
    }

    /// The origin of the URL, serialized (the `origin` getter of the URL Standard): ada
    /// `get_origin` (`url_aggregator.cpp:895-920`). A special URL other than `file` gives
    /// `scheme://host[:port]`; a `blob:` URL gives the origin of its path when the path parses
    /// as an `http:` or `https:` URL (with the limit of this URL); every other URL gives
    /// `null` (an opaque origin).
    ///
    /// ```
    /// let origin = |s: &str| ep9_url::parse(s.as_bytes(), None).unwrap().origin();
    /// assert_eq!(origin("https://example.com:8443/a?b"), "https://example.com:8443");
    /// assert_eq!(origin("blob:https://example.com/uuid"), "https://example.com");
    /// assert_eq!(origin("file:///tmp/x"), "null");
    /// assert_eq!(origin("data:text/plain,x"), "null");
    /// ```
    pub fn origin(&self) -> String {
        if self.is_special() {
            // Return a new opaque origin.
            if self.scheme_type == SchemeType::File {
                return "null".to_owned();
            }
            return format!("{}//{}", self.protocol(), self.host());
        }

        if self.get_protocol() == b"blob:" {
            let path = self.get_pathname();
            if !path.is_empty() {
                // ada: ada::parse<ada::url_aggregator>(path), with the global limit.
                if let Ok(out) = parser::parse_url_impl::<true>(path, None, self.max_len)
                    && matches!(out.scheme_type, SchemeType::Http | SchemeType::Https)
                {
                    // If pathURL's scheme is not "http" and not "https", then return a new
                    // opaque origin.
                    return format!("{}//{}", out.protocol(), out.host());
                }
            }
        }

        // Return a new opaque origin.
        "null".to_owned()
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A full parse with no limit; it must succeed.
    fn url(input: &str) -> Url {
        parser::parse_url_impl::<true>(input.as_bytes(), None, u32::MAX).unwrap()
    }

    /// A setter call with the flow given: the result (`None` for `set_search` and
    /// `set_hash`).
    type Setter = fn(&mut Url, &mut Flow) -> Option<bool>;

    /// Each setter with an input that changes most URLs (and one that grows them by much).
    const SETTERS: [(&str, Setter); 21] = [
        ("set_protocol", |u, f| Some(u.set_protocol_in(b"wss", f))),
        ("set_protocol (not special)", |u, f| {
            Some(u.set_protocol_in(b"git+ssh", f))
        }),
        ("set_username", |u, f| Some(u.set_username_in(b"us er", f))),
        ("set_username (empty)", |u, f| {
            Some(u.set_username_in(b"", f))
        }),
        ("set_password", |u, f| Some(u.set_password_in(b"p@ss", f))),
        ("set_password (empty)", |u, f| {
            Some(u.set_password_in(b"", f))
        }),
        ("set_port", |u, f| Some(u.set_port_in(b"8080", f))),
        ("set_port (empty)", |u, f| Some(u.set_port_in(b"", f))),
        ("set_pathname", |u, f| {
            Some(u.set_pathname_in(b"/a/../b c/./d", f))
        }),
        ("set_pathname (//)", |u, f| {
            Some(u.set_pathname_in(b"//p", f))
        }),
        ("set_search", |u, f| {
            u.set_search_in(b"?q=a b'", f);
            None
        }),
        ("set_search (empty)", |u, f| {
            u.set_search_in(b"", f);
            None
        }),
        ("set_hash", |u, f| {
            u.set_hash_in(b"#fr ag", f);
            None
        }),
        ("set_hash (empty)", |u, f| {
            u.set_hash_in(b"", f);
            None
        }),
        ("set_host", |u, f| {
            Some(u.set_host_or_hostname::<false>(b"example.org:81", f))
        }),
        ("set_host (IPv4)", |u, f| {
            Some(u.set_host_or_hostname::<false>(b"0", f))
        }),
        ("set_host (empty)", |u, f| {
            Some(u.set_host_or_hostname::<false>(b"", f))
        }),
        ("set_hostname", |u, f| {
            Some(u.set_host_or_hostname::<true>(b"[1:0::2]", f))
        }),
        ("set_hostname (localhost)", |u, f| {
            Some(u.set_host_or_hostname::<true>(b"localhost", f))
        }),
        ("set_href", |u, f| {
            Some(u.set_href_in(
                b"https://u:p@example.com:8443/p?q#h",
                std::mem::replace(f, Flow::new()),
            ))
        }),
        ("set_href (not special)", |u, f| {
            Some(u.set_href_in(b"foo:/.//p?q#h", std::mem::replace(f, Flow::new())))
        }),
    ];

    /// URLs of each form: special, not special, with and without an authority, a "/.", an
    /// opaque path, `file`, credentials, a port, a query and a fragment.
    const FIXTURES: [&str; 12] = [
        "http://example.com/",
        "https://user:pass@example.com:8080/path?query=1#hash",
        "foo:/x",
        "foo:/.//p?q#h",
        "foo://h/p",
        "foo:/?q",
        "non-spec:/.//p",
        "file:///C:/a",
        "file://host/x",
        "data:space   ?q#h",
        "blob:https://example.com/u",
        "http://[::1]:81/?#",
    ];

    /// `p3_setters_at_every_bound_match_or_restore` restores 451 times at the pin; it must
    /// restore more than this (the cases must not shrink to none).
    const RESTORED_MIN: usize = 400;

    /// R38 rule P-3 on the setters at every small bound of the offsets that the fixture fits
    /// in (as every URL fits in `MAX_OFFSET`): each setter on each fixture gives what it gives
    /// with no bound, or (when an offset would pass the bound) false and the URL as it was. In
    /// a debug build, a broken flow with no snapshot also fails the `debug_assert` of
    /// `check_url_size`.
    ///
    /// ```text
    ///  fixture x setter --(no bound)--> want, its result
    ///  fixture x setter --(bound b)---> want and its result, or false and the fixture
    /// ```
    #[test]
    fn p3_setters_at_every_bound_match_or_restore() {
        let mut restored = 0;
        for href in FIXTURES {
            let base = url(href);
            for (what, setter) in SETTERS {
                let mut want = base.clone();
                let want_result = setter(&mut want, &mut Flow::new());
                assert!(want.validate(), "{what} on {href}\n{}", want.to_diagram());
                let from = u32::try_from(base.buffer.len()).unwrap();
                let top = u32::try_from(want.buffer.len().max(base.buffer.len())).unwrap() + 2;
                for bound in from..=top {
                    let mut u = base.clone();
                    let mut flow = Flow::with_max_offset(bound);
                    let result = setter(&mut u, &mut flow);
                    assert!(
                        u.validate(),
                        "{what} on {href}, bound {bound}\n{}",
                        u.to_diagram()
                    );
                    if u == want && result == want_result {
                        continue;
                    }
                    assert_eq!(
                        u,
                        base,
                        "{what} on {href}, bound {bound}: not the result with no bound and \
                         not the URL before\n{}",
                        u.to_diagram()
                    );
                    assert_ne!(result, Some(true), "{what} on {href}, bound {bound}");
                    restored += 1;
                }
            }
        }
        assert!(restored > RESTORED_MIN, "{restored} restores");
    }

    /// The setter calls of `SETTERS` with no limit check in ada: the empty-input paths that
    /// only remove.
    const NO_LIMIT_CHECK: [&str; 3] =
        ["set_port (empty)", "set_search (empty)", "set_hash (empty)"];

    /// The length limit of the URL (`max_len`, rule P-3) at every value near the result: the
    /// setter gives what it gives with no limit when the result fits, else false and the URL
    /// as it was. As in ada, the 3 empty-input paths that only remove (`set_port`,
    /// `set_search`, `set_hash` with `""`) have no limit check.
    #[test]
    fn p3_setters_at_every_limit_match_or_restore() {
        for href in FIXTURES {
            for (what, setter) in SETTERS {
                if what.starts_with("set_href") {
                    continue; // the parser checks its own limit (tests/max_input_length.rs)
                }
                let base = url(href);
                let mut want = base.clone();
                let want_result = setter(&mut want, &mut Flow::new());
                let from = base.buffer.len().min(want.buffer.len()).max(2) - 2;
                let to = base.buffer.len().max(want.buffer.len()) + 2;
                for limit in from..=to {
                    let mut base = base.clone();
                    base.max_len = u32::try_from(limit).unwrap();
                    let mut want = want.clone();
                    want.max_len = base.max_len;
                    let mut u = base.clone();
                    let result = setter(&mut u, &mut Flow::new());
                    if want.buffer.len() <= limit || NO_LIMIT_CHECK.contains(&what) {
                        assert_eq!(u, want, "{what} on {href}, limit {limit}");
                        assert_eq!(result, want_result, "{what} on {href}, limit {limit}");
                    } else {
                        assert_eq!(u, base, "{what} on {href}, limit {limit}");
                        assert_ne!(result, Some(true), "{what} on {href}, limit {limit}");
                    }
                }
            }
        }
    }

    /// When the host setters take a snapshot (ada `set_host_or_hostname`, `:707-718`, and rule
    /// P-3): at ada's 3x bound, for a byte at or above 0x80 before the first `#` (not after
    /// it), and at the hard bound of the offsets.
    #[test]
    fn host_setter_snapshot_rule() {
        let mut u = url("http://example.com/"); // 19 bytes
        let flow = Flow::new();
        assert!(!u.host_setter_needs_snapshot(b"h", &flow));
        assert!(u.host_setter_needs_snapshot(b"\xc3\x9f", &flow));
        assert!(u.host_setter_needs_snapshot(b"a\x80#", &flow));
        assert!(!u.host_setter_needs_snapshot(b"a#\xc3\x9f", &flow));
        // ada's bound: 19 + 3 * 10 + 16 = 65.
        u.max_len = 65;
        assert!(!u.host_setter_needs_snapshot(b"0123456789", &flow));
        assert!(u.host_setter_needs_snapshot(b"0123456789a", &flow));
        u.max_len = u32::MAX;
        assert!(!Flow::with_max_offset(65).may_pass(19, 10));
        assert!(Flow::with_max_offset(65).may_pass(19, 11));
        assert!(u.host_setter_needs_snapshot(b"0123456789a", &Flow::with_max_offset(65)));
        // The other setters: the same 2 bounds, and no byte scan.
        assert!(u.snapshot(10, &Flow::new()).is_none());
        assert!(u.snapshot(11, &Flow::with_max_offset(65)).is_some());
        u.max_len = 65;
        assert!(u.snapshot(11, &Flow::new()).is_some());
    }

    /// The "/." of `set_pathname` (ada `:388-397`): its 3 moves are checked first, so a move
    /// that does not fit leaves the URL as it was (rule P-3).
    #[test]
    fn dash_dot_insert_checks_its_moves_first() {
        // "foo:" with the path "//p", no "/." and a query (the state before the insert):
        // pathname_start 4, search_start 7.
        let mut base = url("foo:/?q");
        base.buffer = crate::href::Href::from_slice(b"foo://p?q");
        base.components.search_start = 7;
        assert_eq!(base.get_pathname(), b"//p");
        assert!(!base.has_authority() && !base.has_dash_dot());
        for bound in [5, 6, 8] {
            let mut u = base.clone();
            let mut flow = Flow::with_max_offset(bound);
            u.insert_dash_dot_if_needed(&mut flow);
            assert!(flow.too_long, "bound {bound}");
            assert_eq!(u, base, "bound {bound}\n{}", u.to_diagram());
        }
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(9);
        u.insert_dash_dot_if_needed(&mut flow);
        assert!(!flow.too_long);
        assert_eq!(u.href(), "foo:/.//p?q");
        assert!(u.validate());
        // Through the setter: the snapshot goes back, and the setter gives false.
        let mut u = url("foo:/?q");
        assert!(!u.set_pathname_in(b"//p", &mut Flow::with_max_offset(8)));
        assert_eq!(u, url("foo:/?q"));
        assert!(u.set_pathname_in(b"//p", &mut Flow::with_max_offset(9)));
        assert_eq!(u.href(), "foo:/.//p?q");
    }

    /// ada basic_tests `get_href_size_after_setters`, `get_href_size_empty_components` and
    /// `get_href_size_all_port_lengths` (the rest of ada's get_href_size tests is in
    /// `parser.rs`).
    #[test]
    fn get_href_size_after_setters() {
        let mut u = url("https://user:pass@example.com:8080/path?q=1#frag");
        assert_eq!(u.get_href_size(), u.href().len());
        let steps: [Setter; 9] = [
            |u, _| Some(u.set_username(b"newuser")),
            |u, _| Some(u.set_password(b"newpass")),
            |u, _| Some(u.set_pathname(b"/new/path")),
            |u, _| {
                u.set_search(b"?new=search");
                None
            },
            |u, _| {
                u.set_hash(b"#newhash");
                None
            },
            |u, _| Some(u.set_port(b"9090")),
            // ada's host here is a .com name; a reserved name stands in.
            |u, _| Some(u.set_hostname(b"other.example")),
            |u, _| Some(u.set_protocol(b"http")),
            |u, _| Some(u.set_href(b"http://x")),
        ];
        for step in steps {
            step(&mut u, &mut Flow::new());
            assert_eq!(u.get_href_size(), u.href().len());
        }

        let mut u = url("http://x");
        assert_eq!(u.get_href_size(), u.href().len());
        u.set_search(b"");
        assert_eq!(u.get_href_size(), u.href().len());
        u.set_hash(b"");
        assert_eq!(u.get_href_size(), u.href().len());

        // Ports with 1 through 5 digits.
        for port in ["1", "80", "443", "8080", "65535"] {
            let mut u = url("http://example.com/");
            u.set_port(port.as_bytes());
            assert_eq!(u.get_href_size(), u.href().len(), "{port}");
        }
    }

    /// The F review, finding C2: a long clean query or fragment goes into the href in one copy
    /// (the url-pct body of this process, or the scalar form), so the inline href of
    /// `http://h/?old` spills once, into exactly the size it needs, and does not grow (before
    /// the fix the vector bodies copied 32 bytes at a time and the spilled href grew 5 times,
    /// to 8,064 bytes of room).
    #[test]
    fn a_long_clean_search_or_hash_spills_once() {
        let t0 = std::time::Instant::now();
        let clean = vec![b'a'; 4096];
        let mut u = url("http://h/?old");
        assert!(!u.buffer.is_heap());
        u.set_search(&clean);
        assert_eq!((u.buffer.len(), u.buffer.capacity()), (4106, 4106));
        let mut u = url("http://h/?old");
        u.set_hash(&clean);
        assert_eq!((u.buffer.len(), u.buffer.capacity()), (4110, 4110));
        assert!(t0.elapsed().as_secs() < 10, "{:?}", t0.elapsed());
    }

    /// The origin (ada `get_origin`): a special URL but `file`, a `blob:` URL whose path is an
    /// `http:` or `https:` URL, and `null` for the rest.
    #[test]
    fn origin_cases() {
        for (href, origin) in [
            ("https://example.com:8443/a?b#c", "https://example.com:8443"),
            ("http://example.com:80/", "http://example.com"),
            ("ws://[::1]/", "ws://[::1]"),
            ("file:///x", "null"),
            ("file://host/x", "null"),
            ("blob:https://example.com:1/u", "https://example.com:1"),
            ("blob:http://example.com/u", "http://example.com"),
            ("blob:ftp://example.com/u", "null"),
            ("blob:file:///x", "null"),
            ("blob:", "null"),
            ("blob:not a url", "null"),
            ("blob:blob:https://example.com/", "null"),
            ("foo://example.com/", "null"),
            ("data:text/plain,x", "null"),
        ] {
            assert_eq!(url(href).origin(), origin, "{href}");
        }
        // The path is parsed with the limit of the URL.
        let mut u = url("blob:https://example.com/u");
        u.max_len = 20;
        assert_eq!(u.origin(), "null");
        u.max_len = 26;
        assert_eq!(u.origin(), "https://example.com");
    }
}
