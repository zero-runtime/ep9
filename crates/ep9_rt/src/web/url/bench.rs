//! R39 ticket A-1 (BOUNDARY-SPLIT): the 4 boundary steps of research 38 section 10.3 as host
//! functions, only in a build with the cargo feature `url-bench` (no shipped build turns it on).
//! The global `ep9UrlBench` (writable, not enumerable, configurable, as `URL`) holds:
//!
//! | Entry | Step | What runs (the steps of `parse` in url.rs, cut after the step) |
//! |---|---|---|
//! | `echo(s, base, out)` | 1 | the host call: gives back its first argument |
//! | `scan(s, base, out)` | 2 | + the string arguments, the flattens, the view and the ASCII scan: gives the ASCII flag |
//! | `scanParse(s, base, out)` | 3 | + `ep9_url::parse` (the base first, when it is a string): gives whether it parsed |
//! | `parse(s, base, out)` | 4 | + the 9 numbers in the array `out` and the href string |
//! | `parseNoNumbers(s, base, out)` | 4 - the numbers | the same, and the array is not written; s4 - s4n is the cost of the 9 numbers (R39 ticket A-3) |
//!
//! tools/url-ref/url-new.js modes s1 to s4 call them; a step is a mode minus the one before it
//! (tools/url-ref/README.md, "The A-1 split"). Mode s4n calls `parseNoNumbers` (R39 ticket A-3:
//! share9 = s4 - s4n; README "The A-3 boundary VM read"). Rust keeps no JS value (H40 rule 3).

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, JsString, Local, PropertyDescriptor};

use super::{parse, utf8_of, with_scratch};
use crate::node::object_of;

/// The name of the global.
pub(super) const GLOBAL: &str = "ep9UrlBench";

/// The entries of the global, in step order (then the A-3 entry): name, `length`, function.
const BENCH: [(&str, u32, HostFn); 5] = [
    ("echo", 3, bench_echo),
    ("scan", 3, bench_scan::<false>),
    ("scanParse", 3, bench_scan::<true>),
    ("parse", 3, bench_parse::<true>),
    ("parseNoNumbers", 3, bench_parse::<false>),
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

/// The string argument `i`, or a `TypeError`.
fn string_arg<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    i: usize,
    what: &str,
) -> JsResult<Local<'s, JsString>> {
    match args.get(i).as_string() {
        Some(s) => Ok(s),
        None => Err(cx.throw_type_error(&format!("{GLOBAL}.{what} needs a string"))),
    }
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

/// Steps 2 (`PARSE` false) and 3 (`PARSE` true): the start of `parse`.
fn bench_scan<'s, const PARSE: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let what = if PARSE { "scanParse" } else { "scan" };
    let input = string_arg(cx, &args, 0, what)?;
    let base = args.get(1).as_string();
    // Both flattens (GC points) come before the views.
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

/// Step 4; `NUMBERS` false: without the 9 numbers (R39 ticket A-3, mode s4n).
fn bench_parse<'s, const NUMBERS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "parse")?;
    let Some([href, _, _, numbers @ ..]) = parse(cx, input, args.get(1).as_string())? else {
        return Ok(Local::undefined());
    };
    if NUMBERS && let Some(out) = args.get(2).as_object() {
        // (-1 is an omitted part: the largest number of ada)
        let of = |v: Local<'s>| f64::from(v.as_int32().unwrap_or(0).cast_unsigned());
        cx.set_index_numbers(out, 0, &numbers.map(of))?;
    }
    Ok(href)
}
