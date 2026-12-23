//! `n.requestUrl` of `lib/fetch.js` (R40 W2-1): the URL step of undici's Request constructor
//! (`new URL(input)` with no base, then the credentials check) over the `ep9_url` parser, with
//! the string boundary of `web/url.rs`.
//!
//! ```text
//!  n.requestUrl(s, any)  s does not parse                          ─► 0
//!                        a user name or a password, and not any    ─► 1
//!                        the href equals the ASCII bytes of s      ─► s itself (0 allocations;
//!                                                                     for most s no Url either)
//!                        else                                      ─► a new string: the href
//! ```
//!
//! `any` (a boolean) is true for a referrer, which may have credentials. The string is
//! flattened (a GC point) before the view of its units; the view ends before a new string is
//! made. No JS runs here.

use ep9_url::{Parsed, UrlComponents};
use ep9_vm::{Args, Cx, JsResult, Local};

use super::super::url::{string_arg, utf8_of, with_scratch};

/// `n.requestUrl(s, any)`.
pub(super) fn host_request_url<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "requestUrl")?;
    let any = cx.to_boolean(args.get(1));
    let flat = cx.flatten(input)?;
    let parsed = with_scratch(|a, _b| {
        let (bytes, ascii) = utf8_of(cx.json_units(flat), a);
        Some(match ep9_url::parse_or_same(bytes, None).ok()? {
            Parsed::Same { components, .. } => (None, has_credentials(&components)),
            Parsed::Url(url) if ascii && url.as_bytes() == bytes => (None, url.has_credentials()),
            Parsed::Url(url) => {
                let credentials = url.has_credentials();
                (Some(url), credentials)
            }
        })
    });
    match parsed {
        None => Ok(Local::number(0.0)),
        Some((_, true)) if !any => Ok(Local::number(1.0)),
        Some((None, _)) => Ok(input.into()),
        Some((Some(url), _)) => Ok(cx.new_string(url.href())?.into()),
    }
}

/// Whether a URL with the offsets `c` has a user name or a password (`Url::has_credentials`): a
/// user name has bytes after the `//`, a password starts with its `:`.
fn has_credentials(c: &UrlComponents) -> bool {
    c.protocol_end + 2 < c.username_end || c.host_start > c.username_end
}
