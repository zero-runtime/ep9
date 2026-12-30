//! Modules in `data:` URLs (node's `dataURLProcessor` and the format of its `get_format.js`).
//!
//! ```text
//!  data:text/javascript,export default 1        the text behind the first comma, %XX decoded
//!  data:text/javascript;base64,ZXhwb3J0…        the same, then base64
//!  data:application/json,{"a": 1}               a JSON module
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use super::{Format, ResolveError};
use crate::web::base64;

/// The media type of the URL `url` as node's errors show it: `type/subtype` in front of the first comma.
fn media_type(url: &str) -> Option<&str> {
    let head = url.strip_prefix("data:")?.split_once(',')?.0;
    let mime = head.split(';').next()?;
    let (ty, subtype) = mime.split_once('/')?;
    (!ty.is_empty() && !subtype.is_empty()).then_some(mime)
}

/// The format of the module of `url`; `None`: node has none for this media type.
pub(super) fn format(url: &str) -> Option<Format> {
    let mime = media_type(url)?;
    let script = ["text/javascript", "application/javascript"];
    if script.iter().any(|s| mime.trim().eq_ignore_ascii_case(s)) {
        return Some(Format::Esm);
    }
    (mime == "application/json").then_some(Format::Json)
}

/// The bytes of the body; `None`: the URL has no comma, or the base64 text is bad.
pub(super) fn body(url: &str) -> Option<Vec<u8>> {
    let url = url.split('#').next()?;
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    let body = percent_decode(body.as_bytes());
    let head = head.trim_matches(['\t', '\n', '\x0c', '\r', ' ']);
    let is_base64 = head.len() >= 6
        && head
            .get(head.len() - 6..)
            .is_some_and(|end| end.eq_ignore_ascii_case("base64"))
        && head
            .get(..head.len() - 6)
            .is_some_and(|rest| rest.trim_end_matches(' ').ends_with(';'));
    if is_base64 {
        return base64::decode(&body).ok();
    }
    Some(body)
}

/// Each `%XX` is a byte; another `%` stays.
fn percent_decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, tail)) = rest.split_first() {
        let hex = |b: &u8| char::from(*b).to_digit(16);
        if byte == b'%'
            && let [a, b, tail @ ..] = tail
            && let (Some(a), Some(b)) = (hex(a), hex(b))
            && let Ok(byte) = u8::try_from(a * 16 + b)
        {
            out.push(byte);
            rest = tail;
        } else {
            out.push(byte);
            rest = tail;
        }
    }
    out
}

/// The text of the module `url`, or node's error for a URL with no text.
pub(super) fn text(url: &str) -> Result<String, ResolveError> {
    match body(url) {
        Some(body) => Ok(String::from_utf8_lossy(&body).into_owned()),
        None => {
            let e = ResolveError::new("ERR_INVALID_URL", "Invalid URL".to_string());
            Err(e.with("input", url.to_string()))
        }
    }
}

/// The error of a URL whose media type is no format of a module, or that has no text at all.
pub(super) fn bad(url: &str) -> ResolveError {
    text(url).err().unwrap_or_else(|| {
        let mime = media_type(url).unwrap_or("null");
        let message = format!("Unknown module format: {mime} for URL {url}");
        ResolveError::new("ERR_UNKNOWN_MODULE_FORMAT", message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        for (url, want) in [
            ("data:text/javascript,1", Some(Format::Esm)),
            ("data:TEXT/JavaScript;charset=utf-8,1", Some(Format::Esm)),
            ("data:application/javascript;base64,MQ==", Some(Format::Esm)),
            ("data:application/json,1", Some(Format::Json)),
            ("data:Application/json,1", None),
            ("data:text/css,1", None),
            ("data:text/javascript", None),
            ("data:,1", None),
            ("data:/x,1", None),
            ("data:x/,1", None),
        ] {
            assert_eq!(format(url), want, "{url}");
        }
    }

    #[test]
    fn bodies() {
        for (url, want) in [
            ("data:text/javascript,a%20b", Some("a b")),
            ("data:,%zz%4", Some("%zz%4")),
            ("data:,a,b#c", Some("a,b")),
            ("data:,", Some("")),
            ("data:x", None),
            ("data:;base64,YWI=", Some("ab")),
            ("data:;base64,YWI", Some("ab")),
            ("data:;BASE64 ,YW%49", Some("ab")),
            ("data:; base64,YWI=", Some("ab")),
            ("data:base64,YWI=", Some("YWI=")),
            ("data:;base64,Y", None),
            ("data:;base64,Y*==", None),
            ("data:\u{e9}\u{e9}\u{e9},x", Some("x")),
        ] {
            let body = body(url).map(|b| String::from_utf8_lossy(&b).into_owned());
            assert_eq!(body.as_deref(), want, "{url}");
        }
    }
}
