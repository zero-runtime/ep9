// Ported for ep9 from ada-url src/url_aggregator.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/unicode.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/unicode.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The host parser of the URL type: ada's `url_aggregator::parse_host`, `parse_ipv4`,
//! `parse_ipv6` and `parse_opaque_host` (`url_aggregator.cpp:547-683, 1131-1383`), and
//! `unicode::to_ascii`, the domain to ASCII step around the IDNA module (R38 section 3).
//!
//! ```text
//!  parse_host(input)                                         url_aggregator.cpp:547-683
//!   ""                                       -> Err
//!   "[" .. "]"                               -> parse_ipv6(the inside)       :1210-1360
//!   the scheme is not special                -> parse_opaque_host            :1362-1383
//!   a.b.c.d, decimal (try_parse_ipv4_fast)   -> the input (a final '.' dropped), IPv4
//!   no forbidden byte (so ASCII)             -> lowered; ends in a number -> parse_ipv4
//!   a '%'; the decoded bytes: the same test  -> the same, on the decoded bytes
//!   else  to_ascii(input)                                     unicode.cpp:678-694
//!           percent-decode; idna::to_ascii                    ada_idna.cpp:6558-6701
//!             (all ASCII -> lowercase; else UTS 46 ToASCII, a failure -> Err)
//!           an empty result, a forbidden domain byte -> Err
//!         ends in a number -> parse_ipv4(the result)          :1131-1208
//!         else             -> the host
//! ```
//!
//! **Rule P-2.** ada keeps the result of these functions twice: the `bool` it returns and the
//! `is_valid` flag of the URL, which it sets to false on each failure (26 `return is_valid =
//! false` lines here; a 27th is in the AVX-512 block, not ported) and to true on 4 fast paths
//! (`:594, 617, 629, 649`). Here each function returns `Result<(), ParseError>`, and each `Err`
//! names its ada line. The `is_valid = true` lines become `Ok`: a `Url` has no flag, so there is
//! no false flag for them to reset (the setter bug that ada's `:594`-style lines fix,
//! `tests/basic_tests.cpp:1502-1516`, cannot happen here).
//!
//! **A failure changes nothing.** At v4.1.1 every failure returns before the first buffer edit
//! (R38 section 2.1, reason 4); the tests check that the URL equals its clone after each `Err`.
//!
//! **The host type.** An IPv4 or IPv6 host sets `host_type`; a domain or an opaque host leaves
//! it as it was, as in ada (only the parser's start sets ada's `DEFAULT`, `parser.cpp:1150,
//! 1537`). A test pins this.
//!
//! **The IDNA step.** ada's `unicode::to_ascii` percent-decodes the host and calls
//! `ada::idna::to_ascii` ([`crate::idna`], phase U2). That function lowercases an all-ASCII
//! input and returns it (`from_ascii_to_ascii`, also for an `xn--` label: at v4.1.1 ada checks
//! no Punycode in an ASCII input, so `parse_host` here has no "xn-" test, step S3); it maps,
//! normalizes, checks and Punycode-encodes every other input, and fails it with "" (U1b had a
//! failure here until U2; U2 put the call in).
//!
//! Not ported: ada's AVX-512 IPv6 kernel (`url_aggregator.cpp:1218-1232`; R38 section 2.2), its
//! `ada_log` lines, and the `get_hostname()` start value of `to_ascii`'s out argument (`:659`;
//! `to_ascii` writes the argument only on success, so the start value is never read).

use std::borrow::Cow;

use crate::character_sets;
use crate::checkers;
use crate::error::ParseError;
use crate::helpers;
use crate::idna;
use crate::ip;
use crate::serializers::{self, IpText};
use crate::unicode;
use crate::url::{Flow, HostType, Url};

/// The index of the first `%` of `input`, `None` for none: ada's `input.find('%')`.
fn find_percent(input: &[u8]) -> Option<usize> {
    helpers::find_byte(input, b'%')
}

/// A domain to ASCII: percent-decodes `plain` (from `first_percent`, the index of its first
/// `%`; `None` for no `%`), runs the IDNA step ([`idna::to_ascii_into`]), and refuses an empty
/// result or one with a forbidden domain code point. Returns the ASCII host, or `None` for a
/// failure. ada `unicode::to_ascii` (`unicode.cpp:678-694`, declared at `unicode.h:27-69`); ada
/// writes the host into an out argument and returns `bool`. ada's input is a non-empty host
/// (`parse_host` refuses an empty one first).
pub(crate) fn to_ascii(plain: &[u8], first_percent: Option<usize>) -> Option<Vec<u8>> {
    // ada: a std::string that owns the decoded bytes and a view that points at it or at plain.
    let input: Cow<'_, [u8]> = match first_percent {
        Some(_) => Cow::Owned(unicode::percent_decode(plain, first_percent)),
        None => Cow::Borrowed(plain),
    };
    // ada::idna::to_ascii(std::string_view) gives "" on a failure (ada_idna.cpp:6695-6701).
    let mut idna_ascii = Vec::new();
    if !idna::to_ascii_into(&input, &mut idna_ascii) {
        idna_ascii.clear();
    }
    if idna_ascii.is_empty() || unicode::contains_forbidden_domain_code_point(&idna_ascii) {
        return None;
    }
    Some(idna_ascii)
}

// The host parser (url_aggregator.cpp). Each one takes the flow of its parse or setter.
/// The address of `input`, the text inside `[` and `]` (the URL Standard IPv6 parser): the first
/// part of ada `url_aggregator::parse_ipv6` (`url_aggregator.cpp:1210-1346`), its scalar body. A
/// function of its own (step U3), because the fast path reads an address with no URL.
fn ipv6_address(input: &[u8]) -> Result<[u16; 8], ParseError> {
    // At most 45 bytes: 6 pieces, 6 ':' and a dotted IPv4 address.
    if input.is_empty() || input.len() > 45 {
        return Err(ParseError::Invalid); // ada :1215
    }
    let mut address = [0u16; 8];
    // ada walks a pointer to `end`; here `pointer` is an index into `input`. ada's
    // `compress` of -1 (none) is `None`.
    let end = input.len();
    let at = |i: usize| input.get(i).copied();
    let digit = |i: usize| input.get(i).copied().filter(u8::is_ascii_digit);
    let mut pointer = 0usize;
    let mut piece_index = 0usize;
    let mut compress: Option<usize> = None;

    if at(pointer) == Some(b':') {
        if input.len() == 1 || at(1) != Some(b':') {
            return Err(ParseError::Invalid); // ada :1240
        }
        pointer += 2;
        piece_index += 1;
        compress = Some(piece_index);
    }

    while pointer != end {
        if piece_index == 8 {
            return Err(ParseError::Invalid); // ada :1248
        }
        if at(pointer) == Some(b':') {
            if compress.is_some() {
                return Err(ParseError::Invalid); // ada :1252
            }
            pointer += 1;
            piece_index += 1;
            compress = Some(piece_index);
            continue;
        }

        let (length, value) = ip::parse_hex_piece(input, &mut pointer);

        if pointer != end && at(pointer) == Some(b'.') {
            if length == 0 {
                return Err(ParseError::Invalid); // ada :1264
            }
            pointer -= length;
            if piece_index > 6 {
                return Err(ParseError::Invalid); // ada :1268
            }
            let mut numbers_seen = 0u32;
            while pointer != end {
                if numbers_seen > 0 {
                    if at(pointer) == Some(b'.') && numbers_seen < 4 {
                        pointer += 1;
                    } else {
                        return Err(ParseError::Invalid); // ada :1278
                    }
                }
                // ada: `pointer == end` or a byte that is not a digit.
                let Some(d) = digit(pointer) else {
                    return Err(ParseError::Invalid); // ada :1282
                };
                let mut ipv4_piece = u32::from(d - b'0');
                pointer += 1;
                if let Some(d) = digit(pointer) {
                    if ipv4_piece == 0 {
                        return Err(ParseError::Invalid); // ada :1288
                    }
                    ipv4_piece = ipv4_piece * 10 + u32::from(d - b'0');
                    pointer += 1;
                    if let Some(d) = digit(pointer) {
                        ipv4_piece = ipv4_piece * 10 + u32::from(d - b'0');
                        pointer += 1;
                        if ipv4_piece > 255 {
                            return Err(ParseError::Invalid); // ada :1296
                        }
                    }
                }
                // ada: static_cast<uint16_t>(address[i] * 0x100 + ipv4_piece). The piece
                // is 0 or one number (at most 255) before, so the value fits.
                if let Some(slot) = address.get_mut(piece_index) {
                    *slot = (u32::from(*slot) * 0x100 + ipv4_piece) as u16;
                }
                numbers_seen += 1;
                if numbers_seen == 2 || numbers_seen == 4 {
                    piece_index += 1;
                }
            }
            if numbers_seen != 4 {
                return Err(ParseError::Invalid); // ada :1309
            }
            break;
        }

        if length == 0 {
            return Err(ParseError::Invalid); // ada :1315
        }

        if pointer != end && at(pointer) == Some(b':') {
            pointer += 1;
            if pointer == end {
                return Err(ParseError::Invalid); // ada :1321
            }
        } else if pointer != end {
            return Err(ParseError::Invalid); // ada :1324
        }

        if let Some(slot) = address.get_mut(piece_index) {
            *slot = value;
        }
        piece_index += 1;
    }

    if let Some(compress) = compress {
        // `piece_index` only grows after `compress` is set, so `right >= 0`.
        if piece_index > compress {
            let right = piece_index - compress;
            let dest = 8 - right;
            let src = compress;
            if dest != src {
                // ada moves the pieces after the "::" to the end, the last one first.
                for i in (0..right).rev() {
                    let piece = address.get(src + i).copied().unwrap_or(0);
                    if let Some(slot) = address.get_mut(dest + i) {
                        *slot = piece;
                    }
                    if let Some(slot) = address.get_mut(src + i) {
                        *slot = 0;
                    }
                }
            }
        }
    } else if piece_index != 8 {
        return Err(ParseError::Invalid); // ada :1344
    }
    Ok(address)
}

/// An IPv6 host of the simple absolute path (step U3).
pub(crate) struct Ipv6Host {
    /// The position after its `]`.
    pub(crate) end: usize,
    /// Its serialization, with the brackets.
    pub(crate) serialized: IpText<41>,
    /// Whether the text of the host is its serialization.
    pub(crate) same: bool,
}

/// The IPv6 host that starts with the `[` at `start` (step U3). `None` for a host with no `[`, for a
/// text that is no address, and for one that no delimiter ends: the general parser then decides.
pub(crate) fn ipv6_host(input: &[u8], start: usize) -> Option<Ipv6Host> {
    let window = input.get(start..).filter(|w| w.first() == Some(&b'['))?;
    // The longest address has 45 bytes between the brackets.
    let window = window.get(..47).unwrap_or(window);
    let close = window.iter().position(|&c| c == b']')?;
    let end = start + close + 1;
    if !matches!(input.get(end), None | Some(b'/' | b'?' | b'#' | b':')) {
        return None;
    }
    let serialized = serializers::ipv6(&ipv6_address(window.get(1..close)?).ok()?);
    let same = window.get(..=close)? == serialized.as_bytes();
    Some(Ipv6Host {
        end,
        serialized,
        same,
    })
}

impl Url {
    /// Parses `input` as the host of this URL and writes it into the buffer: ada
    /// `url_aggregator::parse_host` (`url_aggregator.cpp:547-683`, declared at
    /// `url_aggregator.h:419`). See the module docs for the order of the paths. `Err` leaves
    /// the URL as it was (rule P-2).
    pub(crate) fn parse_host(&mut self, input: &[u8], flow: &mut Flow) -> Result<(), ParseError> {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if input.is_empty() {
            return Err(ParseError::Invalid); // ada :553
        }
        // If input starts with '[', it must end with ']': the IPv6 address inside.
        if input.first() == Some(&b'[') {
            if input.last() != Some(&b']') {
                return Err(ParseError::Invalid); // ada :559
            }
            let inside = input.get(1..input.len() - 1).unwrap_or_default();
            return self.parse_ipv6(inside, flow);
        }

        // A host of a URL that is not special is an opaque host.
        if !self.is_special() {
            return self.parse_opaque_host(input, flow);
        }

        // The fast path of a pure-decimal IPv4 address.
        let fast_result = checkers::try_parse_ipv4_fast(input);
        if fast_result < checkers::IPV4_FAST_FAIL {
            match input.strip_suffix(b".") {
                Some(head) => self.update_base_hostname(head, flow),
                None => self.update_base_hostname(input, flow),
            }
            self.host_type = HostType::Ipv4;
            debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
            // P-2: ada `is_valid = true` (:594).
            return Ok(());
        }
        let is_forbidden_or_upper = unicode::contains_forbidden_domain_code_point_or_upper(input);
        if is_forbidden_or_upper & 1 == 0 {
            if is_forbidden_or_upper & 2 != 0 {
                // ada: a std::string copy (no heap block up to 15 bytes); here a stack array of
                // 64 bytes, the heap above.
                let mut stack = [0u8; 64];
                let mut heap = Vec::new();
                let lowered = unicode::lowered_copy(input, &mut stack, &mut heap);
                // ada checks IPv4 before the edit, so a failure leaves the buffer as it is.
                if checkers::is_ipv4(lowered) {
                    return self.parse_ipv4(lowered, false, flow);
                }
                self.update_base_hostname(lowered, flow);
                // P-2: ada `is_valid = true` (:617).
                return Ok(());
            }
            if checkers::is_ipv4(input) {
                return self.parse_ipv4(input, false, flow);
            }
            self.update_base_hostname(input, flow);
            // P-2: ada `is_valid = true` (:629).
            return Ok(());
        } else if let Some(first_percent) = find_percent(input) {
            let mut decoded = unicode::percent_decode(input, Some(first_percent));
            let decoded_flags = unicode::contains_forbidden_domain_code_point_or_upper(&decoded);
            if decoded_flags & 1 == 0 {
                if decoded_flags & 2 != 0 {
                    unicode::to_lower_ascii(&mut decoded);
                }
                if checkers::is_ipv4(&decoded) {
                    return self.parse_ipv4(&decoded, false, flow);
                }
                self.update_base_hostname(&decoded, flow);
                // P-2: ada `is_valid = true` (:649).
                return Ok(());
            }
        }
        // A forbidden code point (every byte at or above 0x80 is one): the full domain to ASCII.
        // ada comes here for "xn-" too, where an ASCII host is only lowered (step S3).
        // P-2: ada `is_valid = ada::unicode::to_ascii(...)` (:660).
        let Some(host) = to_ascii(input, find_percent(input)) else {
            return Err(ParseError::Invalid); // ada :663
        };
        if host
            .iter()
            .any(|&c| unicode::is_forbidden_domain_code_point(c))
        {
            return Err(ParseError::Invalid); // ada :670
        }
        // If the ASCII domain ends in a number, it is an IPv4 address.
        if checkers::is_ipv4(&host) {
            return self.parse_ipv4(&host, false, flow);
        }
        self.update_base_hostname(&host, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        Ok(())
    }

    /// Parses `input` as an IPv4 address (the URL Standard IPv4 parser) and writes its
    /// serialization as the host: ada `url_aggregator::parse_ipv4` (`url_aggregator.cpp:
    /// 1131-1208`, declared at `url_aggregator.h:377-383`).
    ///
    /// `in_place` tells that the buffer already holds `input` as the host: a pure-decimal
    /// address with no final `.` is then not written again. Every ada caller at v4.1.1 gives
    /// `false`; the argument is kept for the upgrade diff. (ada also copies an input that
    /// points into the buffer first; a `&[u8]` cannot alias `&mut self` here.)
    pub(crate) fn parse_ipv4(
        &mut self,
        input: &[u8],
        in_place: bool,
        flow: &mut Flow,
    ) -> Result<(), ParseError> {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if input.is_empty() {
            return Err(ParseError::Invalid); // ada :1137
        }
        let trailing_dot = input.last() == Some(&b'.');
        let input = if trailing_dot {
            let head = input.get(..input.len() - 1).unwrap_or_default();
            if head.is_empty() {
                return Err(ParseError::Invalid); // ada :1143
            }
            head
        } else {
            input
        };

        let fast = checkers::try_parse_ipv4_fast(input);
        if fast < checkers::IPV4_FAST_FAIL {
            // Pure decimal: keep the buffer when it already holds the address; else write
            // the input (its final '.' dropped).
            if !(in_place && !trailing_dot) {
                self.update_base_hostname(input, flow);
            }
            self.host_type = HostType::Ipv4;
            debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
            return Ok(());
        }

        // ada walks a pointer `p` to `end`; here `p` is an index into `input`.
        let end = input.len();
        let mut p = 0usize;
        let mut ipv4: u64 = 0;
        let mut digit_count: u32 = 0;
        let mut pure_decimal_count = 0u32;
        // ada `goto ipv4_done`: the last number ended the input.
        let mut done = false;
        while digit_count < 4 && p < end {
            let Some((segment, pure)) = ip::parse_ipv4_number(input, &mut p) else {
                return Err(ParseError::Invalid); // ada :1173
            };
            if pure {
                pure_decimal_count += 1;
            }
            if p >= end {
                // The last number fills the bits that are left: 32, 24, 16 or 8.
                let bits = 32 - digit_count * 8;
                if segment >= (1u64 << bits) {
                    return Err(ParseError::Invalid); // ada :1181
                }
                ipv4 = (ipv4 << bits) | segment;
                done = true;
                break;
            }
            if segment > 255 || input.get(p) != Some(&b'.') {
                return Err(ParseError::Invalid); // ada :1187
            }
            ipv4 = (ipv4 << 8) | segment;
            p += 1;
            digit_count += 1;
        }
        if !done && (digit_count != 4 || p != end) {
            return Err(ParseError::Invalid); // ada :1193
        }
        // ada `ipv4_done:`.
        if in_place && pure_decimal_count == 4 && !trailing_dot {
            // The buffer already holds the address.
        } else {
            self.update_base_hostname(serializers::ipv4(ipv4).as_bytes(), flow);
        }
        self.host_type = HostType::Ipv4;
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        Ok(())
    }

    /// Parses `input` (the text inside `[` and `]`) as an IPv6 address (the URL Standard IPv6
    /// parser) and writes its serialization, with the brackets, as the host: ada
    /// `url_aggregator::parse_ipv6` (`url_aggregator.cpp:1210-1360`, declared at
    /// `url_aggregator.h:385-389`), its scalar body. The host is not written again when it is
    /// already the serialization.
    pub(crate) fn parse_ipv6(&mut self, input: &[u8], flow: &mut Flow) -> Result<(), ParseError> {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        let address = ipv6_address(input)?;
        // Serialize once; no edit when the host is already the serialization. P-3: a broken
        // flow does not read the host (its offsets may have moved in part); the edit then
        // returns at once.
        let serialized = serializers::ipv6(&address);
        if flow.too_long || self.get_hostname() != serialized.as_bytes() {
            self.update_base_hostname(serialized.as_bytes(), flow);
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        self.host_type = HostType::Ipv6;
        Ok(())
    }

    /// Parses `input` as an opaque host (the host of a URL that is not special) and writes it,
    /// percent-encoded with the C0 control set: ada `url_aggregator::parse_opaque_host`
    /// (`url_aggregator.cpp:1362-1383`, declared at `url_aggregator.h:391-395`). A forbidden
    /// host code point is a failure.
    pub(crate) fn parse_opaque_host(
        &mut self,
        input: &[u8],
        flow: &mut Flow,
    ) -> Result<(), ParseError> {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if input
            .iter()
            .any(|&c| unicode::is_forbidden_host_code_point(c))
        {
            return Err(ParseError::Invalid); // ada :1367
        }
        // The UTF-8 percent-encoding of input with the C0 control percent-encode set; a new
        // buffer only when a byte needs it.
        let idx = unicode::percent_encode_index(input, &character_sets::C0_CONTROL_PERCENT_ENCODE);
        if idx == input.len() {
            self.update_base_hostname(input, flow);
        } else {
            let encoded = unicode::percent_encode_from(
                input,
                &character_sets::C0_CONTROL_PERCENT_ENCODE,
                idx,
            );
            self.update_base_hostname(&encoded, flow);
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::components::{OMITTED, UrlComponents};
    use crate::scheme::SchemeType;

    const OM: u32 = OMITTED;

    /// A URL from its href and its offsets `[protocol_end, username_end, host_start,
    /// host_end, port, pathname_start, search_start, hash_start]`; it must validate.
    fn mk(href: &str, c: [u32; 8], t: SchemeType) -> Url {
        let [
            protocol_end,
            username_end,
            host_start,
            host_end,
            port,
            pathname_start,
            search_start,
            hash_start,
        ] = c;
        let u = Url {
            buffer: crate::href::Href::from_slice(href.as_bytes()),
            components: UrlComponents {
                protocol_end,
                username_end,
                host_start,
                host_end,
                port,
                pathname_start,
                search_start,
                hash_start,
            },
            max_len: u32::MAX,
            scheme_type: t,
            host_type: HostType::Default,
            has_opaque_path: false,
        };
        assert!(u.validate(), "{href}\n{}", u.to_diagram());
        u
    }

    // The URLs a host lands in: where the parser is when it reaches the host state (an
    // empty host after "//"), and a full URL (the setters of U3).
    fn https_empty() -> Url {
        mk("https://", [6, 8, 8, 8, OM, 8, OM, OM], SchemeType::Https)
    }
    fn https_full() -> Url {
        mk(
            "https://u:p@old.invalid:8080/p?q#f",
            [6, 9, 11, 23, 8080, 28, 30, 32],
            SchemeType::Https,
        )
    }
    fn ws_credentials() -> Url {
        mk("ws://u:p@", [3, 6, 8, 9, OM, 9, OM, OM], SchemeType::Ws)
    }
    fn foo_empty() -> Url {
        mk(
            "foo://",
            [4, 6, 6, 6, OM, 6, OM, OM],
            SchemeType::NotSpecial,
        )
    }
    fn foo_full() -> Url {
        mk(
            "foo://u@old:1/p?q#f",
            [4, 7, 7, 11, 1, 13, 15, 17],
            SchemeType::NotSpecial,
        )
    }
    fn foo_no_authority() -> Url {
        mk(
            "foo:/p",
            [4, 4, 4, 4, OM, 4, OM, OM],
            SchemeType::NotSpecial,
        )
    }

    /// The 8 parts of a URL but the hostname.
    fn rest(u: &Url) -> [String; 7] {
        [
            u.protocol(),
            u.username(),
            u.password(),
            u.port(),
            u.pathname(),
            u.search(),
            u.hash(),
        ]
        .map(String::from)
    }

    /// Runs `f` on a clone of `base` with a fresh flow. On `Ok`: the URL validates, every part
    /// but the hostname is as it was, and the result is the hostname and the host type. On
    /// `Err`: the URL equals `base` (rule P-2: a failure changes nothing).
    #[track_caller]
    fn run(
        base: &Url,
        input: &[u8],
        f: impl FnOnce(&mut Url, &mut Flow) -> Result<(), ParseError>,
    ) -> Option<(String, HostType)> {
        let mut u = base.clone();
        let mut flow = Flow::new();
        let r = f(&mut u, &mut flow);
        let what = format!("{} on {}", input.escape_ascii(), base.href());
        assert!(!flow.too_long, "{what}");
        match r {
            Ok(()) => {
                assert!(u.validate(), "{what}\n{}", u.to_diagram());
                assert_eq!(rest(&u), rest(base), "{what}");
                let host = if u.port().is_empty() {
                    u.hostname().to_string()
                } else {
                    format!("{}:{}", u.hostname(), u.port())
                };
                assert_eq!(u.host(), host, "{what}");
                Some((u.hostname().to_string(), u.host_type))
            }
            Err(ParseError::Invalid) => {
                assert_eq!(u, *base, "{what}: a failure changes nothing");
                None
            }
        }
    }

    /// `parse_host(input)` on `base`.
    #[track_caller]
    fn host(base: &Url, input: &[u8]) -> Option<(String, HostType)> {
        run(base, input, |u, f| u.parse_host(input, f))
    }

    /// `parse_host(input)` gives the hostname `want` (and the host type `t`) on every base of
    /// its kind, or fails (`want` = `None`) on each.
    #[track_caller]
    fn check(special: bool, input: &[u8], want: Option<&str>, t: HostType) {
        let bases = if special {
            [https_empty(), https_full(), ws_credentials()]
        } else {
            [foo_empty(), foo_full(), foo_no_authority()]
        };
        for base in &bases {
            let got = host(base, input);
            let want = want.map(|w| (w.to_string(), t));
            assert_eq!(got, want, "{} on {}", input.escape_ascii(), base.href());
        }
    }

    const D: HostType = HostType::Default;
    const V4: HostType = HostType::Ipv4;
    const V6: HostType = HostType::Ipv6;

    #[test]
    fn fixtures() {
        for u in [
            https_empty(),
            https_full(),
            ws_credentials(),
            foo_empty(),
            foo_full(),
            foo_no_authority(),
        ] {
            assert!(u.validate());
        }
        assert_eq!(
            rest(&https_full()),
            ["https:", "u", "p", "8080", "/p", "?q", "#f"].map(String::from)
        );
        assert_eq!(https_full().hostname(), "old.invalid");
        assert_eq!(ws_credentials().hostname(), "");
        assert_eq!(foo_full().hostname(), "old");
    }

    /// Each path of `parse_host` (module docs), on a special URL.
    #[test]
    fn parse_host_paths() {
        let rows: &[(&[u8], Option<&str>, HostType)] = &[
            // Empty, and the bracket test.
            (b"", None, D),
            (b"[", None, D),
            (b"[::1", None, D),
            (b"[]", None, D),
            (b"[::1]", Some("[::1]"), V6),
            // The fast decimal IPv4 path: the input as it is, a final '.' dropped.
            (b"192.168.0.1", Some("192.168.0.1"), V4),
            (b"192.168.0.1.", Some("192.168.0.1"), V4),
            (b"255.255.255.255.", Some("255.255.255.255"), V4),
            // No forbidden byte, no upper case: the input as it is, or IPv4.
            (b"example.com", Some("example.com"), D),
            (b"ex-ample.com", Some("ex-ample.com"), D),
            (b"0x7f.1", Some("127.0.0.1"), V4),
            (b"1.2", Some("1.0.0.2"), V4),
            (b"0300.0250.0.1", Some("192.168.0.1"), V4),
            (b"1.2.3.256", None, D),
            (b".", Some("."), D),
            (b"localhost", Some("localhost"), D),
            // Upper case: lowered.
            (b"EXAMPLE.com", Some("example.com"), D),
            (b"Ex-Ample.COM", Some("ex-ample.com"), D),
            (b"0X7F.1", Some("127.0.0.1"), V4),
            (b"0XG.1", None, D),
            // "xn-": the to_ascii path (its ASCII half lowercases; v4.1.1 checks no Punycode in
            // an ASCII host).
            (b"xn--ls8h", Some("xn--ls8h"), D),
            (b"XN--LS8H", Some("xn--ls8h"), D),
            (b"a.xn--a", Some("a.xn--a"), D),
            (b"xn--", Some("xn--"), D),
            (b"xn-", Some("xn-"), D),
            (b"xn--1.2.3.4", None, D),
            (b"xn--a.1.2", None, D),
            (b"xn--a.0x1", None, D),
            // A '%': decoded first.
            (b"a%2Eb", Some("a.b"), D),
            (b"%41%42.c", Some("ab.c"), D),
            (b"%65xample.com", Some("example.com"), D),
            (b"1%2E2%2E3%2E4", Some("1.2.3.4"), V4),
            (b"%31%2e%32%2e%33%2e%34", Some("1.2.3.4"), V4),
            (b"%78n--a", Some("xn--a"), D),
            (b"%58N--A", Some("xn--a"), D),
            (b"%30x%31.2", Some("1.0.0.2"), V4),
            // A forbidden code point, raw or after the decode: a failure.
            (b"a b", None, D),
            (b"a%20b", None, D),
            (b"%25", None, D),
            (b"%zz", None, D),
            (b"a%", None, D),
            (b"%00", None, D),
            (b"%2F", None, D),
            (b"a\x7fb", None, D),
            (b"a%7Fb", None, D),
            (b"a]", None, D),
            (b"a:b", None, D),
            (b"a@b", None, D),
            (b"a\tb", None, D),
            // A byte at or above 0x80 after the decode: the IDNA step (crate::idna), raw or
            // escaped; its result is then a domain or an IPv4 address.
            (b"\xc3\xa9", Some("xn--9ca"), D),
            (b"%C3%A9", Some("xn--9ca"), D),
            (b"a.\xe2\x98\x83", Some("a.xn--n3h"), D),
            (b"B\xc3\xbccher.DE", Some("xn--bcher-kva.de"), D),
            (b"a\xe3\x80\x82b", Some("a.b"), D),
            (
                b"\xef\xbc\x91\xef\xbc\x92\xef\xbc\x97.0.0.1",
                Some("127.0.0.1"),
                V4,
            ),
            (
                b"\xef\xbc\x90\xef\xbd\x98\xef\xbc\x97\xef\xbc\xa6.1",
                Some("127.0.0.1"),
                V4,
            ),
            (b"\xef\xbc\x91.2.3.256", None, D),
            // ... and its failures: an IDNA failure, bad UTF-8, an empty result, a forbidden
            // code point in the result (U+FF05 maps to '%', U+2A74 to "::=").
            (b"xn--a.%C3%9F", None, D),
            (b"xn--te\xc5\xa1la", None, D),
            (b"\xe2\x80\x8d.example", None, D),
            (b"\x80", None, D),
            (b"%C3", None, D),
            (b"\xc2\xad", None, D),
            (b"a\xef\xbc\x85b", None, D),
            (b"a\xe2\xa9\xb4b", None, D),
        ];
        for &(input, want, t) in rows {
            check(true, input, want, t);
        }
    }

    /// Each `Err` line of `parse_ipv4` and its success forms (called direct: `parse_host`
    /// calls it only for a host that ends in a number).
    #[test]
    fn parse_ipv4_cases() {
        let rows: &[(&[u8], Option<&str>)] = &[
            (b"", None),           // :1137
            (b".", None),          // :1143
            (b"0x1g", None),       // :1173 (a bad hex digit)
            (b"1.08", None),       // :1173 (a bad octal digit)
            (b"4294967296", None), // :1173 (above 0xFFFF_FFFF)
            (b"a.1", None),        // :1173 (not a number)
            (b"1.2..3", None),     // :1173 (an empty number)
            (b"1.16777216", None), // :1181 (the last number fills 24 bits)
            (b"1.2.65536", None),  // :1181
            (b"1.2.3.256", None),  // :1181
            (b"256.1", None),      // :1187 (a number above 255 before a '.')
            (b"1.2.3.4.5", None),  // :1193 (a fifth number)
            // One '.' is dropped, and try_parse_ipv4_fast takes one more: ada writes the input
            // with that '.' (parse_host never gets here: is_ipv4 refuses "..").
            (b"1.2.3.4..", Some("1.2.3.4.")),
            (b"0", Some("0.0.0.0")),
            (b"0.", Some("0.0.0.0")),
            (b"0x", Some("0.0.0.0")),
            (b"0xffffffff", Some("255.255.255.255")),
            (b"4294967295", Some("255.255.255.255")),
            (b"037777777777", Some("255.255.255.255")),
            (b"1.2", Some("1.0.0.2")),
            (b"1.2.3", Some("1.2.0.3")),
            (b"1.0x10.010.4", Some("1.16.8.4")),
            (b"1.2.3.4", Some("1.2.3.4")),
            (b"1.2.3.4.", Some("1.2.3.4")),
            (b"01.2.3.4", Some("1.2.3.4")),
        ];
        for &(input, want) in rows {
            for base in [https_empty(), https_full(), ws_credentials()] {
                let got = run(&base, input, |u, f| u.parse_ipv4(input, false, f));
                assert_eq!(
                    got,
                    want.map(|w| (w.to_string(), V4)),
                    "{}",
                    input.escape_ascii()
                );
            }
        }
    }

    /// `in_place`: a pure-decimal address with no final '.' is not written again (ada's
    /// callers give it only when the buffer holds the address; every v4.1.1 caller gives
    /// false).
    #[test]
    fn parse_ipv4_in_place() {
        let base = mk(
            "https://1.2.3.4/p",
            [6, 8, 8, 15, OM, 15, OM, OM],
            SchemeType::Https,
        );
        // The fast path and the general path with 4 decimal numbers: no edit.
        for input in [&b"1.2.3.4"[..], b"9.9.9.9", b"1.2.3.04x"] {
            let mut u = base.clone();
            let mut flow = Flow::new();
            if u.parse_ipv4(input, true, &mut flow).is_ok() {
                assert_eq!(u.href(), "https://1.2.3.4/p", "{}", input.escape_ascii());
                assert_eq!(u.host_type, V4);
            }
        }
        // A final '.', or a number that is not decimal: written.
        for (input, want) in [
            (&b"1.2.3.4."[..], "1.2.3.4"),
            (b"0x1.2.3.4", "1.2.3.4"),
            (b"1.2.3", "1.2.0.3"),
            (b"1.2.3.4..", "1.2.3.4."),
        ] {
            let got = run(&base, input, |u, f| u.parse_ipv4(input, true, f));
            assert_eq!(
                got,
                Some((want.to_string(), V4)),
                "{}",
                input.escape_ascii()
            );
        }
        // The general path with 4 decimal numbers in place: "01.2.3.4" is octal, so it is
        // written; "1.2.3.4" through the general loop needs a fast-path miss, which a
        // 4-decimal-number input never has.
        let got = run(&base, b"01.2.3.4", |u, f| {
            u.parse_ipv4(b"01.2.3.4", true, f)
        });
        assert_eq!(got, Some(("1.2.3.4".to_string(), V4)));
    }

    /// Each `Err` line of `parse_ipv6` (the inside of the brackets) and its success forms.
    #[test]
    fn parse_ipv6_cases() {
        let long = [b'1'; 46];
        let rows: &[(&[u8], Option<&str>)] = &[
            (b"", None),                      // :1215
            (&long, None),                    // :1215 (above 45 bytes)
            (b":", None),                     // :1240
            (b":1", None),                    // :1240
            (b"1:2:3:4:5:6:7:8:9", None),     // :1248
            (b"1::2::3", None),               // :1252
            (b":::", None),                   // :1252
            (b"::.1.2.3", None),              // :1264 (no hex digit before a '.')
            (b"1:2:3:4:5:6:7:1.2.3.4", None), // :1268 (no room for 2 pieces)
            (b"::1.2.3.4.5", None),           // :1278 (a fifth number)
            (b"::1.2.3x", None),              // :1278
            (b"::1.2..3", None),              // :1282
            (b"::1.2.3.", None),              // :1282 (the end after a '.')
            (b"::1.02.3.4", None),            // :1288 (a leading zero)
            (b"::1.256.3.4", None),           // :1296
            (b"::1.2345.3.4", None),          // :1278 (a fourth digit)
            (b"::1.2.3", None),               // :1309
            (b"g::", None),                   // :1315
            (b"1::g", None),                  // :1315
            (b"1:", None),                    // :1321
            (b"1:2:3:4:5:6:7:", None),        // :1321
            (b"12345::", None),               // :1324 (a fifth hex digit)
            (b"1:2x", None),                  // :1324
            (b"1:2:3:4:5:6:7", None),         // :1344
            (b"1", None),                     // :1344
            (b"::", Some("[::]")),
            (b"::1", Some("[::1]")),
            (b"1::", Some("[1::]")),
            (b"1:2:3:4:5:6:7::", Some("[1:2:3:4:5:6:7:0]")),
            (b"::1:2:3:4:5:6:7", Some("[0:1:2:3:4:5:6:7]")),
            (b"1:0:0:2::3", Some("[1:0:0:2::3]")),
            (b"1:0:0:2:0:0:3:4", Some("[1::2:0:0:3:4]")),
            (b"0:0:1:0:0:0:1:0", Some("[0:0:1::1:0]")),
            (b"::ffff:1.2.3.4", Some("[::ffff:102:304]")),
            (b"1:2:3:4:5:6:1.2.3.4", Some("[1:2:3:4:5:6:102:304]")),
            (b"::1.2.3.4", Some("[::102:304]")),
            (b"0000:0:0:0:0:0:0:0001", Some("[::1]")),
            (b"ABCD::EF", Some("[abcd::ef]")),
        ];
        for &(input, want) in rows {
            for base in [https_empty(), https_full(), foo_full()] {
                let got = run(&base, input, |u, f| u.parse_ipv6(input, f));
                assert_eq!(
                    got,
                    want.map(|w| (w.to_string(), V6)),
                    "{}",
                    input.escape_ascii()
                );
            }
        }
        // 45 bytes is the longest input: 6 pieces of 4 digits and a dotted address.
        let max = b"ffff:ffff:ffff:ffff:ffff:ffff:255.255.255.255";
        assert_eq!(max.len(), 45);
        let got = run(&https_empty(), max, |u, f| u.parse_ipv6(max, f));
        assert_eq!(
            got,
            Some(("[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]".to_string(), V6))
        );
    }

    /// Step U3: [`ipv6_host`] takes each host whose address the general parser takes and that a
    /// delimiter or the end follows, and tells whether the text is its serialization. Random
    /// addresses in each form, and one-byte changes of them, through the whole parse: a hit of the
    /// simple absolute path is the general parse, for each kind of rest.
    #[test]
    fn ipv6_hosts_of_the_fast_path() {
        let mut rng = Rng(0x0123_4567_89AB_CDEF);
        let (mut own, mut other) = (0, 0);
        let rounds = match (cfg!(miri), cfg!(debug_assertions)) {
            (true, _) => 60,
            (_, true) => 4_000,
            _ => 20_000,
        };
        for round in 0..rounds {
            let (address, mut text) = ipv6_form(&mut rng);
            if round % 2 == 0 {
                let serialized = serializers::ipv6(&address);
                let serialized = serialized.as_bytes();
                text = serialized[1..serialized.len() - 1].to_vec();
            }
            if round % 5 == 0 && !text.is_empty() {
                let at = rng.below(text.len());
                text[at] = b"0:.f1A[x"[rng.below(8)];
            }
            let host = [b"[", &text[..], b"]"].concat();
            for tail in [
                "",
                "/",
                "?q",
                "#h",
                ":81/x",
                ":/",
                "/a b",
                ":81/%2e/x?'#`",
                ":443",
                ":99999",
                "/a b ",
                "x",
                "]",
                " ",
                "\\p",
                "@h/",
            ] {
                let input = [b"https://", &host[..], tail.as_bytes()].concat();
                let taken = ipv6_host(&input, 8);
                let general = crate::parser::parse_url_body::<true, false>(
                    &input,
                    None,
                    u32::MAX,
                    Flow::new(),
                );
                let parsed = crate::parse(&input, None);
                assert!(parsed == general, "{}", input.escape_ascii());
                let Some(taken) = taken else {
                    // Not an address, or a byte after it that ends no host.
                    assert!(
                        matches!(tail, "x" | "]" | " " | "\\p" | "@h/") || general.is_err(),
                        "{}",
                        input.escape_ascii()
                    );
                    continue;
                };
                assert_eq!(taken.end, 8 + host.len(), "{}", input.escape_ascii());
                let same = taken.same;
                *if same { &mut own } else { &mut other } += 1;
                let Ok(general) = general else {
                    assert_eq!(tail, ":99999", "{}", input.escape_ascii());
                    continue;
                };
                assert_eq!(general.host_type, V6);
                assert_eq!(general.get_hostname() == host, same);
                assert_eq!(general.get_hostname(), taken.serialized.as_bytes());
            }
        }
        assert!(own > 4 * rounds && other > 2 * rounds, "{own} {other}");
        let host = |text: &[u8]| {
            ipv6_host(text, 0).map(|h| (h.end, h.same, h.serialized.as_bytes().to_vec()))
        };
        // The longest serialization, the longest text of an address, and one byte more.
        let long = b"[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]";
        assert_eq!(host(long), Some((41, true, long.to_vec())));
        let mapped = b"[0000:0000:0000:0000:0000:ffff:192.168.100.228]";
        assert_eq!(mapped.len(), 47);
        assert_eq!(
            host(mapped),
            Some((47, false, b"[::ffff:c0a8:64e4]".to_vec()))
        );
        // A text that is shorter than its serialization.
        let longer = b"[1:0:3:4:5:6:7:8]".to_vec();
        assert_eq!(host(b"[1::3:4:5:6:7:8]"), Some((16, false, longer)));
        for none in [
            &b"["[..],
            b"[]",
            b"[::1",
            b"[::1]x",
            b"[::1]]",
            b"[::1%25en0]",
            b"[00000:0000:0000:0000:0000:ffff:192.168.100.228]",
        ] {
            assert_eq!(host(none), None, "{}", none.escape_ascii());
        }
    }

    /// Step U3: a URL whose IPv6 host is written another way (and one that is not), at the inline edge
    /// of the href (126 bytes) and at each limit around its length. The input is as long as the
    /// href, longer, or 1 byte shorter; the limit holds for both.
    #[test]
    fn another_ipv6_form_at_the_edges() {
        for host in [
            "[1::2:0:0:3]",
            "[0:0::1]",
            "[1::3:4:5:6:7:8]",
            "[2001:DB8::A]",
        ] {
            for n in (80..120).step_by(if cfg!(miri) { 13 } else { 1 }) {
                for rest in ["", "?q", "%20 "] {
                    let input = format!("http://{host}/{}{rest}x", "a".repeat(n));
                    let input = input.as_bytes();
                    let general = |max| {
                        crate::parser::parse_url_body::<true, false>(input, None, max, Flow::new())
                    };
                    let url = general(u32::MAX).unwrap();
                    let len = url.href().len().max(input.len()) as u32;
                    for max in [len - 1, len, u32::MAX] {
                        let parsed = crate::parser::parse_url_impl::<true>(input, None, max);
                        assert!(parsed == general(max), "{host} {n} {rest:?} {max}");
                        assert_eq!(parsed.is_ok(), max >= len, "{host} {n} {rest:?} {max}");
                        // The other form of the result has its own test of the limit. The first host
                        // is its own serialization: only there the href can be the input.
                        let or_same = match crate::parser::parse_or_same(input, None, max) {
                            Ok(crate::Parsed::Url(url)) => Ok(url),
                            Ok(crate::Parsed::Same { components, .. }) => {
                                assert_eq!((host, components), ("[1::2:0:0:3]", url.components));
                                assert_eq!(url.href().as_bytes(), input);
                                continue;
                            }
                            Err(e) => Err(e),
                        };
                        assert!(or_same == parsed, "{host} {n} {rest:?} {max}");
                    }
                }
            }
        }
    }

    /// The host is not written again when it is already the serialization (ada `:1348-1353`).
    #[test]
    fn parse_ipv6_keeps_a_canonical_host() {
        let mut u = https_empty();
        let mut flow = Flow::new();
        u.parse_host(b"[1:0::2]", &mut flow).unwrap();
        assert_eq!(u.href(), "https://[1::2]");
        let before = u.clone();
        u.host_type = HostType::Default;
        u.parse_host(b"[1::2]", &mut flow).unwrap();
        assert_eq!(
            (u.buffer.as_slice(), u.components),
            (before.buffer.as_slice(), before.components)
        );
        assert_eq!(u.host_type, V6);
        assert!(!flow.too_long);
    }

    /// `parse_opaque_host`: a forbidden host code point fails; the C0 controls and the bytes
    /// above `~` are percent-encoded; '%' stays.
    #[test]
    fn parse_opaque_host_cases() {
        let rows: &[(&[u8], Option<&str>)] = &[
            (b"host", Some("host")),
            (b"HoSt", Some("HoSt")),
            (b"a%zz%41", Some("a%zz%41")),
            (b"a\x01b", Some("a%01b")),
            (b"a\x7fb", Some("a%7Fb")),
            (b"\xc3\xa9", Some("%C3%A9")),
            (b"~!$&'()*+,;=", Some("~!$&'()*+,;=")),
            (b"1.2.3.4", Some("1.2.3.4")),
            (b"0x7f.1", Some("0x7f.1")),
            (b"xn--a", Some("xn--a")),
            (b"a b", None),
            (b"a#b", None),
            (b"a/b", None),
            (b"a:b", None),
            (b"a<b", None),
            (b"a>b", None),
            (b"a?b", None),
            (b"a@b", None),
            (b"a\\b", None),
            (b"a]b", None),
            (b"a^b", None),
            (b"a|b", None),
            (b"a\x00b", None),
            (b"a\tb", None),
            (b"a\nb", None),
            (b"a\rb", None),
        ];
        for &(input, want) in rows {
            check(false, input, want, D);
        }
        // Through parse_host: brackets are IPv6 also on a URL that is not special; the empty
        // host fails (ada :553: the parser never gives one).
        check(false, b"[::1]", Some("[::1]"), V6);
        check(false, b"[x]", None, D);
        check(false, b"", None, D);
        // A URL with no authority gets its "//" (update_base_hostname).
        let got = host(&foo_no_authority(), b"h");
        assert_eq!(got, Some(("h".to_string(), D)));
        let mut u = foo_no_authority();
        u.parse_host(b"h", &mut Flow::new()).unwrap();
        assert_eq!(u.href(), "foo://h/p");
    }

    /// `to_ascii` (`unicode.cpp:678-694`): the percent-decode, the IDNA step (an ASCII input
    /// is only lowercased) and the checks after it.
    #[test]
    fn to_ascii_cases() {
        let ok = |input: &[u8], want: &[u8]| {
            assert_eq!(
                to_ascii(input, find_percent(input)).as_deref(),
                Some(want),
                "{}",
                input.escape_ascii()
            );
        };
        let fails = |input: &[u8]| {
            assert_eq!(
                to_ascii(input, find_percent(input)),
                None,
                "{}",
                input.escape_ascii()
            );
        };
        ok(b"EXAMPLE.Com", b"example.com");
        ok(b"xn--LS8H", b"xn--ls8h");
        ok(b"xn--a.xn--zca", b"xn--a.xn--zca");
        ok(b"%41.b", b"a.b");
        ok(b"a%2eB", b"a.b");
        ok(b"aa--", b"aa--");
        ok(b"-x", b"-x");
        ok(b"x..y", b"x..y");
        ok(b"1.2.3.4", b"1.2.3.4");
        // Longer than ada's 16,384-byte bound of a non-ASCII input: an ASCII input has none.
        let long = vec![b'A'; 20_000];
        ok(&long, &vec![b'a'; 20_000]);
        // A byte at or above 0x80 after the decode: the IDNA step.
        ok(b"\xc3\xa9", b"xn--9ca");
        ok(b"%C3%A9", b"xn--9ca");
        ok(b"%c3%a9.%41", b"xn--9ca.a");
        ok(b"Fa\xc3\x9f.de", b"xn--fa-hia.de");
        ok(b"\xef\xbc\xa1.b", b"a.b");
        // Non-ASCII, at the 16,384-byte bound of a non-ASCII input and over it.
        let mut at_bound = vec![b'a'; 16_384 - 2];
        at_bound.extend_from_slice("\u{e9}".as_bytes());
        assert!(to_ascii(&at_bound, None).is_some());
        at_bound.insert(0, b'a');
        fails(&at_bound);
        // An empty result, a forbidden code point (raw, decoded, or made by the IDNA map), an
        // IDNA failure, bad UTF-8.
        fails(b"");
        fails(b"a b");
        fails(b"%2F");
        fails(b"%25");
        fails(b"a%");
        fails(b"\x7f");
        fails(b"\xc2\xad");
        fails(b"%C2%AD");
        fails(b"\xef\xbc\x85");
        fails(b"a\xc2\xa0b");
        fails(b"\xe2\x80\x8d.example");
        fails(b"xn--a.\xc3\x9f");
        fails(b"\xff");
        fails(b"%FF");
        // The decode starts at first_percent: a '%' before it is not decoded.
        assert_eq!(to_ascii(b"%41%42", Some(3)), None);
        assert_eq!(to_ascii(b"ab%43", Some(2)).as_deref(), Some(&b"abc"[..]));
    }

    /// ada's host tests, at the level of `parse_host` (the full parse of each comes with U1c):
    /// the host part of each input and the hostname ada expects.
    #[test]
    fn ada_host_tests_at_the_host_level() {
        // ada tests/basic_tests.cpp:67-79, TYPED_TEST(basic_tests, bad_percent_encoding).
        check(true, b"www.google%X%.com", None, D);
        // ada tests/basic_tests.cpp:81-91, TYPED_TEST(basic_tests, spaces_spaces).
        check(true, b"www.google com", None, D);
        // ada tests/basic_tests.cpp:93-101, TYPED_TEST(basic_tests, pluses).
        check(true, b"www.google+com", Some("www.google+com"), D);
        // ada tests/basic_tests.cpp:642-672, TEST(basic_tests,
        // can_parse_consistency_clean_http_frontend): the hosts of its inputs.
        check(true, b"example.com", Some("example.com"), D);
        check(true, b"Example.com", Some("example.com"), D);
        check(true, b"foo_bar.example", Some("foo_bar.example"), D);
        check(true, b"1.2.3.999", None, D);
        check(true, b"xn--", Some("xn--"), D);
        check(true, b"example.com.", Some("example.com."), D);
        check(true, b"%65xample.com", Some("example.com"), D);
        check(true, b"foo.0xffffffff", None, D);
        check(true, b"foo.0xfffffffff", None, D);
        check(true, b"0xfffffffff", None, D);
        check(true, b"example.0x", None, D);
        check(true, b"foo.0x1", None, D);
        check(true, b"0xffffffff", Some("255.255.255.255"), V4);
        // ada tests/basic_tests.cpp:692-710, TEST(basic_tests,
        // can_parse_consistency_percent_encoded_host): the hosts of its inputs.
        check(true, b"%2E", Some("."), D);
        check(true, b"1%2E2%2E3%2E4", Some("1.2.3.4"), V4);
        check(true, b"host%2Eexample", Some("host.example"), D);
        check(true, b"%00", None, D);
        check(true, b"%2F", None, D);
        check(true, b"19%2E68.1.10.", Some("19.68.1.10"), V4);
        check(true, b"'foo", Some("'foo"), D);
        // ada tests/basic_tests.cpp:712-738, TEST(basic_tests,
        // percent_encoded_ipv4_url_aggregator_agree): the hosts of its inputs.
        check(true, b"19%2E68.1.10", Some("19.68.1.10"), V4);
        check(true, b"0xffffffff.", Some("255.255.255.255"), V4);
        check(true, b"%31%2e%32%2e%33%2e%34", Some("1.2.3.4"), V4);
        // ada tests/basic_tests.cpp:1007-1018, TYPED_TEST(basic_tests, url_host_type).
        check(true, b"localhost", Some("localhost"), D);
        check(true, b"0.0.0.0", Some("0.0.0.0"), V4);
        check(
            true,
            b"[2001:db8:3333:4444:5555:6666:7777:8888]",
            Some("[2001:db8:3333:4444:5555:6666:7777:8888]"),
            V6,
        );
        // ada tests/basic_tests.cpp:1038-1042, TYPED_TEST(basic_tests, nodejs_51514).
        check(true, b"1.1.1.256", None, D);
        // ada tests/basic_tests.cpp:1052-1056, TYPED_TEST(basic_tests, nodejs_51619).
        check(true, b"0.0.0.0x100", None, D);
        // ada tests/basic_tests.cpp:1058-1071, TYPED_TEST(basic_tests, ipv4_hex_leading_zeros).
        check(true, b"0x0000000ff", Some("0.0.0.255"), V4);
        check(true, b"0x00000000ff", Some("0.0.0.255"), V4);
        check(true, b"0x100000000", None, D);
        // ada tests/basic_tests.cpp:1073-1088, TYPED_TEST(basic_tests,
        // ipv4_fast_path_malformed_groups).
        check(true, b"1234.5.6.7", None, D);
        check(true, b"1.2345.6.7", None, D);
        check(true, b"1..2.34", None, D);
        check(true, b"12.3..4", None, D);
        check(true, b"12.34.56.78", Some("12.34.56.78"), V4);
        // ada tests/basic_tests.cpp:1097-1131, TYPED_TEST(basic_tests,
        // ipv6_double_colon_boundary_checks).
        check(true, b"[1::2:3:4:5:6:7:8]", None, D);
        check(true, b"[1::2:3:4:5:6:7]", Some("[1:0:2:3:4:5:6:7]"), V6);
        check(true, b"[::abcde]", None, D);
        check(true, b"[::abcd]", Some("[::abcd]"), V6);
        check(true, b"[AB::CD]", Some("[ab::cd]"), V6);
        check(true, b"[:1::2]", None, D);
        check(true, b"[1::2:]", None, D);
        check(true, b"[1::2::3]", None, D);
        // ada tests/basic_tests.cpp:1133-1142, TYPED_TEST(basic_tests,
        // ipv6_full_width_no_compression).
        check(
            true,
            b"[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]",
            Some("[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]"),
            V6,
        );
        check(true, b"[fffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]", None, D);
        // ada tests/basic_tests.cpp:1144-1167, TYPED_TEST(basic_tests,
        // ipv6_serialization_lengths_and_zero_runs): each host, its serialization parsed
        // again, and the host set to "[::1]" and then to the input again.
        let cases: [(&[u8], &str); 8] = [
            (b"[0:0:0:0:0:0:0:0]", "[::]"),
            (b"[0:0:0:0:0:0:0:1]", "[::1]"),
            (b"[2001:0DB8:0:0:0:0:0:1]", "[2001:db8::1]"),
            (b"[::ffff:192.0.2.1]", "[::ffff:c000:201]"),
            (b"[1:0:0:2:0:0:3:4]", "[1::2:0:0:3:4]"),
            (b"[1:2:3:4:5:6:0:0]", "[1:2:3:4:5:6::]"),
            (b"[1:2:3:4:5:6:7:0]", "[1:2:3:4:5:6:7:0]"),
            (
                b"[FFFF:FFFF:FFFF:FFFF:FFFF:FFFF:FFFF:FFFF]",
                "[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]",
            ),
        ];
        for (input, expected) in cases {
            check(true, input, Some(expected), V6);
            check(true, expected.as_bytes(), Some(expected), V6);
            let mut u = https_full();
            let mut flow = Flow::new();
            u.parse_host(input, &mut flow).unwrap();
            u.parse_host(b"[::1]", &mut flow).unwrap();
            assert_eq!(u.hostname(), "[::1]");
            u.parse_host(input, &mut flow).unwrap();
            assert_eq!(u.hostname(), expected);
            assert!(u.validate() && !flow.too_long);
        }
    }

    /// A domain or an opaque host leaves the host type as it was; IPv4 and IPv6 set it (ada
    /// sets `DEFAULT` only at the start of a parse, `parser.cpp:1150, 1537`).
    #[test]
    fn the_host_type_of_a_domain_stays() {
        let mut u = https_full();
        let mut flow = Flow::new();
        u.parse_host(b"1.2.3.4", &mut flow).unwrap();
        assert_eq!(u.host_type, V4);
        u.parse_host(b"example.com", &mut flow).unwrap();
        assert_eq!((u.hostname(), u.host_type), ("example.com", V4));
        u.parse_host(b"[::1]", &mut flow).unwrap();
        assert_eq!(u.host_type, V6);
        u.parse_host(b"xn--a", &mut flow).unwrap();
        assert_eq!((u.hostname(), u.host_type), ("xn--a", V6));
        // A failure leaves it too.
        assert!(u.parse_host(b"1.2.3.256", &mut flow).is_err());
        assert_eq!(u.host_type, V6);
        let mut o = foo_full();
        o.host_type = V4;
        o.parse_host(b"h", &mut flow).unwrap();
        assert_eq!(o.host_type, V4);
        assert!(!flow.too_long);
    }

    /// Rule P-3: a host past the hard bound sets `too_long` (the parse or the setter then
    /// ends, U1c and U3); no panic.
    #[test]
    fn p3_small_hard_bound() {
        let long = vec![b'a'; 64];
        let mut ipv6 = b"[".to_vec();
        ipv6.extend_from_slice(b"1:2:3:4:5:6:7:8]");
        let inputs: [&[u8]; 4] = [&long, b"0x7f.1", &ipv6, b"1.2.3.4"];
        // Each host is longer than 2 bytes, so its end passes the bound of "https://" + 2.
        for input in inputs {
            let mut u = https_empty();
            let mut flow = Flow::with_max_offset(10);
            assert!(u.parse_host(input, &mut flow).is_ok());
            assert!(flow.too_long, "{}", input.escape_ascii());
        }
        // A longer host moves the offsets after it past the bound; a shorter one does not.
        let base = https_full();
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(36);
        assert!(u.parse_host(&long, &mut flow).is_ok());
        assert!(flow.too_long);
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(36);
        assert!(u.parse_host(b"short", &mut flow).is_ok());
        assert!(!flow.too_long && u.validate());
        assert_eq!(u.href(), "https://u:p@short:8080/p?q#f");
        let mut o = foo_full();
        let mut flow = Flow::with_max_offset(20);
        assert!(o.parse_opaque_host(&long, &mut flow).is_ok());
        assert!(flow.too_long);
    }

    /// An independent model of the URL Standard host parser (url.spec.whatwg.org, "host
    /// parsing", "IPv4 parser", "IPv6 parser", "opaque-host parser", "host serializer"),
    /// written from the standard, not from ada. 3 choices follow ada v4.1.1, the oracle of the
    /// port: domain to ASCII of an all-ASCII domain is its ASCII lowercase (ada
    /// `from_ascii_to_ascii`); a domain with a byte at or above 0x80 after the decode goes
    /// through UTS 46 ToASCII, which the model takes from `crate::idna` (the IDNA data tests
    /// check that step); an empty input fails (ada :553).
    mod model {
        use crate::url::HostType;

        /// The host and its kind (`Default` for a domain or an opaque host), or `None`.
        pub(super) fn host(input: &[u8], special: bool) -> Option<(Vec<u8>, HostType)> {
            if input.is_empty() {
                return None;
            }
            if input[0] == b'[' {
                if *input.last().unwrap() != b']' || input.len() < 2 {
                    return None;
                }
                let address = ipv6(&input[1..input.len() - 1])?;
                return Some((ipv6_text(&address).into_bytes(), HostType::Ipv6));
            }
            if !special {
                return opaque(input).map(|h| (h, HostType::Default));
            }
            let domain = percent_decode(input);
            let ascii = if domain.is_ascii() {
                domain.to_ascii_lowercase()
            } else {
                crate::idna::to_ascii(&domain).ok()?.into_bytes()
            };
            if ascii.is_empty() || ascii.iter().any(|&c| forbidden_domain(c)) {
                return None;
            }
            if ends_in_a_number(&ascii) {
                return ipv4(&ascii).map(|n| (ipv4_text(n).into_bytes(), HostType::Ipv4));
            }
            Some((ascii, HostType::Default))
        }

        /// Percent-decode: `%` and 2 hex digits is a byte; every other byte is copied.
        fn percent_decode(input: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            let mut i = 0;
            while i < input.len() {
                if input[i] == b'%' && i + 2 < input.len() {
                    let hex = (char::from(input[i + 1]).to_digit(16))
                        .zip(char::from(input[i + 2]).to_digit(16));
                    if let Some((hi, lo)) = hex {
                        out.push((hi * 16 + lo) as u8);
                        i += 3;
                        continue;
                    }
                }
                out.push(input[i]);
                i += 1;
            }
            out
        }

        fn forbidden_host(c: u8) -> bool {
            b"\0\t\n\r #/:<>?@[\\]^|".contains(&c)
        }

        fn forbidden_domain(c: u8) -> bool {
            forbidden_host(c) || c <= 0x1F || c == b'%' || c == 0x7F
        }

        /// The ends-in-a-number checker.
        fn ends_in_a_number(s: &[u8]) -> bool {
            let mut parts: Vec<&[u8]> = s.split(|&c| c == b'.').collect();
            if parts.last().unwrap().is_empty() {
                if parts.len() == 1 {
                    return false;
                }
                parts.pop();
            }
            let last = parts.last().unwrap();
            if !last.is_empty() && last.iter().all(u8::is_ascii_digit) {
                return true;
            }
            ipv4_number(last).is_ok()
        }

        /// The IPv4 number parser: `Err` for a failure, `Ok(None)` for a number above
        /// `u64::MAX` (it fails the range checks later).
        fn ipv4_number(s: &[u8]) -> Result<Option<u64>, ()> {
            if s.is_empty() {
                return Err(());
            }
            let (digits, radix) = if s.len() >= 2 && (s.starts_with(b"0x") || s.starts_with(b"0X"))
            {
                (&s[2..], 16)
            } else if s.len() >= 2 && s[0] == b'0' {
                (&s[1..], 8)
            } else {
                (s, 10)
            };
            let mut v = Some(0u64);
            for &c in digits {
                let d = char::from(c).to_digit(radix).ok_or(())?;
                v = v
                    .and_then(|v| v.checked_mul(u64::from(radix)))
                    .and_then(|v| v.checked_add(u64::from(d)));
            }
            Ok(v)
        }

        /// The IPv4 parser.
        fn ipv4(s: &[u8]) -> Option<u32> {
            let mut parts: Vec<&[u8]> = s.split(|&c| c == b'.').collect();
            if parts.last().unwrap().is_empty() && parts.len() > 1 {
                parts.pop();
            }
            if parts.len() > 4 {
                return None;
            }
            let mut numbers = Vec::new();
            for part in &parts {
                numbers.push(ipv4_number(part).ok()?);
            }
            let (last, head) = numbers.split_last().unwrap();
            if head.iter().any(|n| n.is_none_or(|n| n > 255)) {
                return None;
            }
            let last = (*last)?;
            if last >= 256u64.pow(5 - numbers.len() as u32) {
                return None;
            }
            let mut ipv4 = last;
            for (i, n) in head.iter().enumerate() {
                ipv4 += n.unwrap() * 256u64.pow(3 - i as u32);
            }
            Some(ipv4 as u32)
        }

        fn ipv4_text(n: u32) -> String {
            format!(
                "{}.{}.{}.{}",
                n >> 24,
                (n >> 16) & 255,
                (n >> 8) & 255,
                n & 255
            )
        }

        /// The IPv6 parser.
        pub(super) fn ipv6(s: &[u8]) -> Option<[u16; 8]> {
            let c = |p: usize| s.get(p).copied();
            let mut address = [0u16; 8];
            let mut piece_index = 0usize;
            let mut compress: Option<usize> = None;
            let mut p = 0usize;
            if c(p) == Some(b':') {
                if c(p + 1) != Some(b':') {
                    return None;
                }
                p += 2;
                piece_index += 1;
                compress = Some(piece_index);
            }
            while c(p).is_some() {
                if piece_index == 8 {
                    return None;
                }
                if c(p) == Some(b':') {
                    if compress.is_some() {
                        return None;
                    }
                    p += 1;
                    piece_index += 1;
                    compress = Some(piece_index);
                    continue;
                }
                let mut value = 0u32;
                let mut length = 0;
                while length < 4 && c(p).is_some_and(|b| b.is_ascii_hexdigit()) {
                    value = value * 16 + char::from(c(p).unwrap()).to_digit(16).unwrap();
                    p += 1;
                    length += 1;
                }
                if c(p) == Some(b'.') {
                    if length == 0 {
                        return None;
                    }
                    p -= length;
                    if piece_index > 6 {
                        return None;
                    }
                    let mut numbers_seen = 0;
                    while c(p).is_some() {
                        let mut ipv4_piece: Option<u32> = None;
                        if numbers_seen > 0 {
                            if c(p) == Some(b'.') && numbers_seen < 4 {
                                p += 1;
                            } else {
                                return None;
                            }
                        }
                        if !c(p).is_some_and(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        while let Some(b) = c(p).filter(u8::is_ascii_digit) {
                            let number = u32::from(b - b'0');
                            ipv4_piece = match ipv4_piece {
                                None => Some(number),
                                Some(0) => return None,
                                Some(v) => Some(v * 10 + number),
                            };
                            if ipv4_piece.unwrap() > 255 {
                                return None;
                            }
                            p += 1;
                        }
                        address[piece_index] =
                            (u32::from(address[piece_index]) * 0x100 + ipv4_piece.unwrap()) as u16;
                        numbers_seen += 1;
                        if numbers_seen == 2 || numbers_seen == 4 {
                            piece_index += 1;
                        }
                    }
                    if numbers_seen != 4 {
                        return None;
                    }
                    break;
                } else if c(p) == Some(b':') {
                    p += 1;
                    c(p)?;
                } else if c(p).is_some() {
                    return None;
                }
                address[piece_index] = value as u16;
                piece_index += 1;
            }
            if let Some(compress) = compress {
                let mut swaps = piece_index - compress;
                piece_index = 7;
                while piece_index != 0 && swaps > 0 {
                    address.swap(piece_index, compress + swaps - 1);
                    piece_index -= 1;
                    swaps -= 1;
                }
            } else if piece_index != 8 {
                return None;
            }
            Some(address)
        }

        /// The IPv6 serializer, with the brackets: the first longest run of 2 or more zero
        /// pieces is "::".
        pub(super) fn ipv6_text(a: &[u16; 8]) -> String {
            let mut compress = None;
            let mut best = 1;
            let mut i = 0;
            while i < 8 {
                let mut j = i;
                while j < 8 && a[j] == 0 {
                    j += 1;
                }
                if j - i > best {
                    best = j - i;
                    compress = Some(i);
                }
                i = j.max(i + 1);
            }
            let mut out = String::from("[");
            let mut ignore0 = false;
            for (k, &piece) in a.iter().enumerate() {
                if ignore0 && piece == 0 {
                    continue;
                }
                ignore0 = false;
                if compress == Some(k) {
                    out.push_str(if k == 0 { "::" } else { ":" });
                    ignore0 = true;
                    continue;
                }
                out.push_str(&format!("{piece:x}"));
                if k != 7 {
                    out.push(':');
                }
            }
            out.push(']');
            out
        }

        /// The opaque-host parser: a forbidden host code point fails; the C0 controls and the
        /// bytes above `~` are percent-encoded.
        fn opaque(s: &[u8]) -> Option<Vec<u8>> {
            if s.iter().any(|&c| forbidden_host(c)) {
                return None;
            }
            let mut out = Vec::new();
            for &b in s {
                if !(0x20..=0x7E).contains(&b) {
                    out.extend_from_slice(format!("%{b:02X}").as_bytes());
                } else {
                    out.push(b);
                }
            }
            Some(out)
        }
    }

    /// A deterministic generator (xorshift64; no multiply, so this file has no wrapping
    /// operation for `tests/guards.rs` to find), so every run tests the same inputs.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn pick<'a>(&mut self, xs: &[&'a [u8]]) -> &'a [u8] {
            xs[self.below(xs.len())]
        }
    }

    /// The pieces of the random hosts: numbers of each IPv4 form, dots, letters of both cases,
    /// "xn-", escapes (valid, bad, forbidden after the decode, non-ASCII), forbidden code
    /// points, and bytes at or above 0x7F.
    const TOKENS: &[&[u8]] = &[
        b"0",
        b"1",
        b"7",
        b"9",
        b"00",
        b"08",
        b"010",
        b"255",
        b"256",
        b"4294967295",
        b"4294967296",
        b"65536",
        b"0x",
        b"0X",
        b"0xff",
        b"0x7F",
        b"0xffffffff",
        b"0x100000000",
        b".",
        b".",
        b".",
        b"..",
        b"a",
        b"b",
        b"e",
        b"f",
        b"g",
        b"x",
        b"z",
        b"A",
        b"F",
        b"X",
        b"Z",
        b"-",
        b"xn--",
        b"XN--",
        b"xn-",
        b"Xn--",
        b"%",
        b"%2e",
        b"%2E",
        b"%41",
        b"%30",
        b"%25",
        b"%zz",
        b"%2",
        b"%20",
        b"%00",
        b"%C3%A9",
        b"%7F",
        b"%78",
        b":",
        b"::",
        b"[",
        b"]",
        b"@",
        b" ",
        b"/",
        b"\\",
        b"#",
        b"?",
        b"^",
        b"|",
        b"<",
        b"\t",
        b"\x01",
        b"\x7f",
        b"\x80",
        b"\xc3\xa9",
        b"~",
        b"_",
        b"+",
        b"!",
        b"$",
    ];

    fn token_host(rng: &mut Rng) -> Vec<u8> {
        let n = 1 + rng.below(8);
        (0..n).flat_map(|_| rng.pick(TOKENS).to_vec()).collect()
    }

    fn hex_digits(rng: &mut Rng, n: usize) -> Vec<u8> {
        (0..n)
            .map(|_| b"0123456789abcdefABCDEF"[rng.below(22)])
            .collect()
    }

    /// A host made of 1 to 5 IPv4 numbers in every form, with 0 to 2 final dots.
    fn ipv4_like(rng: &mut Rng) -> Vec<u8> {
        let mut out = Vec::new();
        for i in 0..1 + rng.below(5) {
            if i > 0 {
                out.push(b'.');
            }
            match rng.below(8) {
                0 => out.extend_from_slice(rng.below(301).to_string().as_bytes()),
                1 => out.extend_from_slice(rng.pick(&[
                    b"4294967295",
                    b"4294967296",
                    b"16777215",
                    b"16777216",
                    b"65535",
                    b"65536",
                    b"99999999999",
                ])),
                2 => {
                    out.extend_from_slice(rng.pick(&[b"0x", b"0X"]));
                    let n = rng.below(11);
                    out.extend(hex_digits(rng, n));
                }
                3 => {
                    out.push(b'0');
                    for _ in 0..1 + rng.below(12) {
                        out.push(b"0123456789"[rng.below(10)]);
                    }
                }
                4 => {}
                5 => out.extend_from_slice(rng.pick(TOKENS)),
                _ => out.extend_from_slice(rng.below(256).to_string().as_bytes()),
            }
        }
        let dots = rng.below(3);
        out.extend(std::iter::repeat_n(b'.', dots));
        out
    }

    /// A random IPv6 address (zero pieces are likely) and one of its texts: 8 pieces with
    /// random case and leading zeros, a "::" for a zero run, a dotted IPv4 tail.
    fn ipv6_form(rng: &mut Rng) -> ([u16; 8], Vec<u8>) {
        let mut a = [0u16; 8];
        for piece in &mut a {
            *piece = match rng.below(4) {
                0 | 1 => 0,
                2 => rng.below(0x100) as u16,
                _ => rng.next() as u16,
            };
        }
        let piece_text = |rng: &mut Rng, v: u16| {
            let mut t = format!("{v:x}").into_bytes();
            while t.len() < 4 && rng.below(3) == 0 {
                t.insert(0, b'0');
            }
            if rng.below(2) == 0 {
                t.make_ascii_uppercase();
            }
            t
        };
        let dotted = rng.below(4) == 0;
        let groups = if dotted { 6 } else { 8 };
        // A zero run inside the groups to write as "::" (none half the time).
        let mut run = None;
        if rng.below(2) == 0 {
            let starts: Vec<usize> = (0..groups).filter(|&i| a[i] == 0).collect();
            if !starts.is_empty() {
                let start = starts[rng.below(starts.len())];
                let mut end = start;
                while end < groups && a[end] == 0 && (end == start || rng.below(4) != 0) {
                    end += 1;
                }
                run = Some((start, end));
            }
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < groups {
            if let Some((start, end)) = run
                && i == start
            {
                out.extend_from_slice(b"::");
                i = end;
                continue;
            }
            if !out.is_empty() && !out.ends_with(b":") {
                out.push(b':');
            }
            let t = piece_text(rng, a[i]);
            out.extend(t);
            i += 1;
        }
        if dotted {
            if !out.is_empty() && !out.ends_with(b":") {
                out.push(b':');
            }
            let v = format!("{}.{}.{}.{}", a[6] >> 8, a[6] & 255, a[7] >> 8, a[7] & 255);
            out.extend_from_slice(v.as_bytes());
        }
        (a, out)
    }

    /// One byte inserted, removed or changed (from the bytes of an IPv6 text).
    fn mutate(rng: &mut Rng, mut s: Vec<u8>) -> Vec<u8> {
        const BYTES: &[u8] = b":.0123456789abcdefABCDEFgx[]%";
        let at = rng.below(s.len() + 1);
        match rng.below(3) {
            0 => s.insert(at, BYTES[rng.below(BYTES.len())]),
            1 if at < s.len() => {
                s.remove(at);
            }
            _ if at < s.len() => s[at] = BYTES[rng.below(BYTES.len())],
            _ => s.push(b':'),
        }
        s
    }

    /// The bases of the random tests, with the special flag. 2 of them start with an IP host
    /// type, so the rule "a domain keeps the host type" is tested too.
    fn bases() -> Vec<(Url, bool)> {
        let mut full = https_full();
        full.host_type = V4;
        let mut foo = foo_full();
        foo.host_type = V6;
        vec![
            (https_empty(), true),
            (full, true),
            (ws_credentials(), true),
            (foo_empty(), false),
            (foo, false),
        ]
    }

    /// The random hosts: one third of each generator.
    fn random_hosts(seed: u64, n: usize) -> Vec<Vec<u8>> {
        let mut rng = Rng(seed);
        (0..n)
            .map(|i| match i % 3 {
                0 => token_host(&mut rng),
                1 => ipv4_like(&mut rng),
                _ => {
                    let (_, text) = ipv6_form(&mut rng);
                    let text = if rng.below(2) == 0 {
                        mutate(&mut rng, text)
                    } else {
                        text
                    };
                    let mut h = b"[".to_vec();
                    h.extend(text);
                    h.push(b']');
                    h
                }
            })
            .collect()
    }

    /// `parse_host` against the model on 30,000 seeded hosts and 5 bases: the same host or
    /// the same failure, the host type, and (in `run`) the other parts and a failure that
    /// changes nothing.
    #[test]
    fn parse_host_matches_the_url_standard_model() {
        let bases = bases();
        let mut counts = [0usize; 4];
        for input in random_hosts(0x9E37_79B9_7F4A_7C15, 30_000) {
            for (base, special) in &bases {
                let want = model::host(&input, *special).map(|(h, t)| {
                    let t = if t == D { base.host_type } else { t };
                    (String::from_utf8(h).unwrap(), t)
                });
                let got = host(base, &input);
                assert_eq!(got, want, "{} on {}", input.escape_ascii(), base.href());
                counts[match &got {
                    None => 0,
                    Some((_, t)) if t == &base.host_type => 1,
                    Some((_, V4)) => 2,
                    Some(_) => 3,
                }] += 1;
            }
        }
        // Each outcome is well covered: failures, domains and opaque hosts, IPv4, IPv6.
        assert!(counts.iter().all(|&c| c > 2_000), "{counts:?}");
    }

    /// The general path of a special host: `parse_host` after its fast paths
    /// (`url_aggregator.cpp:657-682`).
    fn general(u: &mut Url, input: &[u8], flow: &mut Flow) -> Result<(), ParseError> {
        let host = to_ascii(input, find_percent(input)).ok_or(ParseError::Invalid)?;
        if host
            .iter()
            .any(|&c| unicode::is_forbidden_domain_code_point(c))
        {
            return Err(ParseError::Invalid);
        }
        if checkers::is_ipv4(&host) {
            return u.parse_ipv4(&host, false, flow);
        }
        u.update_base_hostname(&host, flow);
        Ok(())
    }

    /// Fast = general (R38 section 9.1, L3): every fast path of `parse_host` gives the URL
    /// that the general path gives, byte for byte, offsets and host type included.
    #[test]
    fn fast_paths_equal_the_general_path() {
        let mut fast_taken = 0usize;
        for input in random_hosts(0x0123_4567_89AB_CDEF, 30_000) {
            if input.first() == Some(&b'[') {
                continue;
            }
            for base in [https_empty(), https_full(), ws_credentials()] {
                let (mut a, mut b) = (base.clone(), base.clone());
                let (mut fa, mut fb) = (Flow::new(), Flow::new());
                let ra = a.parse_host(&input, &mut fa);
                let rb = general(&mut b, &input, &mut fb);
                assert_eq!(ra, rb, "{}", input.escape_ascii());
                assert_eq!(a, b, "{}", input.escape_ascii());
                assert!(!fa.too_long && !fb.too_long);
                // The input took a fast path when the general path would decode or lower it.
                if ra.is_ok()
                    && unicode::contains_forbidden_domain_code_point_or_upper(&input) & 1 == 0
                {
                    fast_taken += 1;
                }
            }
        }
        assert!(fast_taken > 5_000, "{fast_taken}");
    }

    /// IPv6 texts of random addresses (each form, then a one-byte mutation of it): the
    /// model reads each form back to its address, and `parse_ipv6` agrees with the model.
    #[test]
    fn ipv6_forms_round_trip() {
        let mut rng = Rng(0xDEAD_BEEF_CAFE_F00D);
        let mut valid_mutants = 0usize;
        for _ in 0..20_000 {
            let (address, text) = ipv6_form(&mut rng);
            assert_eq!(model::ipv6(&text), Some(address), "{}", text.escape_ascii());
            let want = model::ipv6_text(&address);
            let got = run(&https_empty(), &text, |u, f| u.parse_ipv6(&text, f));
            assert_eq!(got, Some((want, V6)), "{}", text.escape_ascii());
            let m = mutate(&mut rng, text);
            let want = model::ipv6(&m).map(|a| (model::ipv6_text(&a), V6));
            valid_mutants += usize::from(want.is_some());
            let got = run(&https_full(), &m, |u, f| u.parse_ipv6(&m, f));
            assert_eq!(got, want, "{}", m.escape_ascii());
        }
        assert!(valid_mutants > 1_000, "{valid_mutants}");
    }
}
