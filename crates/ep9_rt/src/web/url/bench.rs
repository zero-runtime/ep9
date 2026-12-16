//! R39 ticket A-1 (BOUNDARY-SPLIT): the 4 boundary steps of research 38 section 10.3 as host
//! functions, only in a build with the cargo feature `url-bench` (no shipped build turns it on).
//! The global `ep9UrlBench` (writable, not enumerable, configurable, as `URL`) holds:
//!
//! | Entry | Step | What runs (the code of `host_parse` in url.rs, cut after the step) |
//! |---|---|---|
//! | `echo(s, base, out)` | 1 | the host call: gives back its first argument |
//! | `scan(s, base, out)` | 2 | + the string arguments, the flattens, the view and the ASCII scan: gives the ASCII flag |
//! | `scanParse(s, base, out)` | 3 | + `ep9_url::parse` (the base first, when it is a string): gives whether it parsed |
//! | `parse(s, base, out)` | 4 | `host_parse` itself, the function of `n.parse`: + the 9 numbers and the href string |
//! | `parseNoNumbers(s, base, out)` | 4 - the numbers | `host_parse` with no `write_components`: the holder is not written; s4 - s4n is the cost of the 9 numbers (R39 ticket A-3) |
//!
//! tools/url-ref/url-new.js modes s1 to s4 call them; a step is a mode minus the one before it
//! (tools/url-ref/README.md, "The A-1 split"). Mode s4n calls `parseNoNumbers` (R39 ticket A-3:
//! share9 = s4 - s4n; README "The A-3 boundary VM read"). Rust keeps no JS value (H40 rule 3).

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

use super::{host_parse, href_string, opt_string_arg, string_arg, utf8_of, with_scratch};
use crate::node::object_of;

/// The name of the global.
pub(super) const GLOBAL: &str = "ep9UrlBench";

/// The entries of the global, in step order (then the A-3 entry): name, `length`, function.
const BENCH: [(&str, u32, HostFn); 5] = [
    ("echo", 3, bench_echo),
    ("scan", 3, bench_scan::<false>),
    ("scanParse", 3, bench_scan::<true>),
    ("parse", 3, host_parse),
    ("parseNoNumbers", 3, bench_parse_no_numbers),
];

/// Defines the global `ep9UrlBench` (called by `url::install` with the feature on).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let o = object_of(cx, &BENCH, k.into())?;
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        GLOBAL,
        PropertyDescriptor::data(o.into(), true, false, true),
    )?;
    Ok(())
}

/// Step 1: the host call only.
fn bench_echo<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(args.get(0))
}

/// Steps 2 (`PARSE` false) and 3 (`PARSE` true): the prefix of `host_parse`, statement for
/// statement.
fn bench_scan<'s, const PARSE: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let what = if PARSE { "scanParse" } else { "scan" };
    let input = string_arg(cx, &args, 0, what)?;
    let base = opt_string_arg(&args, 1);
    // Both flattens (GC points) come before the views, as in host_parse.
    let flat_input = cx.flatten(input)?;
    let flat_base = match base {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    let r = with_scratch(|a, b| {
        if PARSE {
            let base_url = match flat_base {
                Some(fb) => {
                    let (bytes, _) = utf8_of(cx.json_units(fb), b);
                    match ep9_url::parse(bytes, None) {
                        Ok(u) => Some(u),
                        Err(_) => return false,
                    }
                }
                None => None,
            };
            let (bytes, _) = utf8_of(cx.json_units(flat_input), a);
            std::hint::black_box(ep9_url::parse(bytes, base_url.as_ref())).is_ok()
        } else {
            if let Some(fb) = flat_base {
                let _ = std::hint::black_box(utf8_of(cx.json_units(fb), b).1);
            }
            let (_, ascii) = utf8_of(cx.json_units(flat_input), a);
            ascii
        }
    });
    Ok(Local::boolean(r))
}

/// Step 4 without the 9 numbers (R39 ticket A-3, mode s4n): `host_parse` statement for
/// statement, with no `write_components` (the holder is not written). It ends with the same
/// `href_string`, so a change to the href string is in this step too.
fn bench_parse_no_numbers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "parseNoNumbers")?;
    let base = opt_string_arg(&args, 1);
    // Both flattens (GC points) come before the views, as in host_parse.
    let flat_input = cx.flatten(input)?;
    let flat_base = match base {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    let parsed = with_scratch(|a, b| {
        let base_url = match flat_base {
            Some(fb) => {
                let (bytes, _) = utf8_of(cx.json_units(fb), b);
                match ep9_url::parse(bytes, None) {
                    Ok(u) => Some(u),
                    Err(_) => return None,
                }
            }
            None => None,
        };
        let (bytes, ascii) = utf8_of(cx.json_units(flat_input), a);
        let url = ep9_url::parse(bytes, base_url.as_ref()).ok()?;
        let reuse = ascii && url.as_bytes() == bytes;
        Some((url, reuse))
    });
    let Some((url, reuse)) = parsed else {
        return Ok(Local::undefined());
    };
    href_string(cx, &url, input, reuse)
}
