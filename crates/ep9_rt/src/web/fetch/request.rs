//! `n.requestUrl` of `lib/fetch.js` (R40 W2-1): the URL step of undici's Request constructor
//! (`new URL(input)` with no base, then the credentials check) over the `ep9_url` parser, with
//! the string boundary of `web/url.rs`.
//!
//! ```text
//!  n.requestUrl(s, any)  s does not parse                          ─► 0
//!                        a user name or a password, and not any    ─► 1
//!                        the href equals the ASCII bytes of s      ─► s itself (0 allocations)
//!                        else                                      ─► a new string: the href
//! ```
//!
//! `any` (a boolean) is true for a referrer, which may have credentials. The string is
//! flattened (a GC point) before the view of its units; the view ends before a new string is
//! made. No JS runs here.

use ep9_vm::{Args, Cx, JsResult, Local};

use super::super::url::{href_string, string_arg, utf8_of, with_scratch};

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
        let url = ep9_url::parse(bytes, None).ok()?;
        let reuse = ascii && url.as_bytes() == bytes;
        Some((url, reuse))
    });
    let Some((url, reuse)) = parsed else {
        return Ok(Local::number(0.0));
    };
    if !any && url.has_credentials() {
        return Ok(Local::number(1.0));
    }
    href_string(cx, &url, input, reuse)
}
