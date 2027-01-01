// Copyright (c) 2018 Fedor Indutny. MIT license (THIRD-PARTY-LICENSE, "llhttp").
// Ported for ep9 from llhttp v9.4.3, src/llhttp/constants.ts, as node v24.22.1 has it.

//! The words of the grammar: the classes of bytes and the methods.

/// A byte of a token (a header name, a chunk extension).
pub(super) const TOKEN: u8 = 1;
/// A byte of the path of a target.
pub(super) const URL: u8 = 2;
/// A byte of the server part of a target.
pub(super) const USERINFO: u8 = 4;
/// A byte of a header value: HTAB, SP, VCHAR, obs-text.
pub(super) const VALUE: u8 = 8;
/// A byte of the text between two quotes: a VALUE that is no quote and no backslash.
pub(super) const QUOTED: u8 = 16;
/// A letter.
pub(super) const ALPHA: u8 = 32;

#[allow(clippy::indexing_slicing)] // (`get` is no const function; a wrong index stops the build)
const fn has(set: &[u8], b: u8) -> bool {
    let mut i = 0;
    while i < set.len() {
        if set[i] == b {
            return true;
        }
        i += 1;
    }
    false
}

/// The classes of each byte.
#[allow(clippy::indexing_slicing)] // (a constant: a wrong index stops the build)
static CLASS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let b = i as u8;
        let mut c = 0;
        let word = b.is_ascii_alphanumeric();
        if b.is_ascii_alphabetic() {
            c |= ALPHA;
        }
        if word || has(b"!#$%&'*+-.^_`|~", b) {
            c |= TOKEN;
        }
        if word || has(b"!\"$%&'()*+,-./:;<=>@[\\]^_`{|}~", b) {
            c |= URL;
        }
        if word || has(b"-_.!~*'()%;:&=+$,", b) {
            c |= USERINFO;
        }
        if b == b'\t' || (b >= 0x20 && b != 0x7f) {
            c |= VALUE;
            if b != b'"' && b != b'\\' {
                c |= QUOTED;
            }
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// Is `b` of the class `class`?
#[inline(always)]
pub(super) fn is(b: u8, class: u8) -> bool {
    CLASS.get(usize::from(b)).is_some_and(|c| c & class != 0)
}

/// The first place from `from` on whose byte is not of `class` (or the end).
#[inline]
pub(super) fn skip(input: &[u8], from: usize, class: u8) -> usize {
    let rest = input.get(from..).unwrap_or_default();
    from + rest
        .iter()
        .position(|&b| !is(b, class))
        .unwrap_or(rest.len())
}

/// [`skip`] for [`VALUE`]: 8 bytes at a time.
#[inline]
pub(super) fn skip_value(input: &[u8], mut from: usize) -> usize {
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    while let Some(block) = input.get(from..).and_then(<[u8]>::first_chunk::<8>) {
        let x = u64::from_ne_bytes(*block);
        // A byte below 0x20 or a DEL sets a high bit. (A neighbour can set one too: then the loop below looks.)
        let low = x.wrapping_sub(ONES * 0x20) & !x;
        let del = x ^ (ONES * 0x7f);
        let del = del.wrapping_sub(ONES) & !del;
        if (low | del) & HIGH != 0 {
            let end = from + 8;
            let at = skip(input.get(..end).unwrap_or(input), from, VALUE);
            if at < end {
                return at;
            }
        }
        from += 8;
    }
    skip(input, from, VALUE)
}

/// The methods in the order of their numbers in llhttp (`HTTP_ALL_METHOD_MAP`): 0 to 34 and 46 are those of
/// HTTP, the others those of RTSP.
pub const METHODS: [&str; 47] = [
    "DELETE",
    "GET",
    "HEAD",
    "POST",
    "PUT",
    "CONNECT",
    "OPTIONS",
    "TRACE",
    "COPY",
    "LOCK",
    "MKCOL",
    "MOVE",
    "PROPFIND",
    "PROPPATCH",
    "SEARCH",
    "UNLOCK",
    "BIND",
    "REBIND",
    "UNBIND",
    "ACL",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "M-SEARCH",
    "NOTIFY",
    "SUBSCRIBE",
    "UNSUBSCRIBE",
    "PATCH",
    "PURGE",
    "MKCALENDAR",
    "LINK",
    "UNLINK",
    "SOURCE",
    "PRI",
    "DESCRIBE",
    "ANNOUNCE",
    "SETUP",
    "PLAY",
    "PAUSE",
    "TEARDOWN",
    "GET_PARAMETER",
    "SET_PARAMETER",
    "REDIRECT",
    "RECORD",
    "FLUSH",
    "QUERY",
];

/// The number of GET, POST, CONNECT, SOURCE and PRI in [`METHODS`].
pub(super) const GET: u8 = 1;
pub(super) const POST: u8 = 3;
pub(super) const CONNECT: u8 = 5;
pub(super) const OPTIONS: u8 = 6;
pub(super) const SOURCE: u8 = 33;
pub(super) const PRI: u8 = 34;

/// Can a request with `HTTP/` have the method `m`?
pub(super) fn is_http(m: u8) -> bool {
    m <= PRI || m == 46
}

/// Can a request with `RTSP/` have the method `m`?
pub(super) fn is_rtsp(m: u8) -> bool {
    matches!(m, GET | POST | OPTIONS | 35..=45)
}

/// True if `text` is a header name or a method: characters of an RFC 7230 token, and not empty.
pub fn is_token(text: &[u8]) -> bool {
    !text.is_empty() && skip(text, 0, TOKEN) == text.len()
}

/// True if `text` is a header value: no control character but the tab, and no 0x7f.
pub fn is_value(text: &[u8]) -> bool {
    skip_value(text, 0) == text.len()
}
