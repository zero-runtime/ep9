// ep9 code, not ported from ada-url (R38 section 12.1, phase U6b: the component, canonicalize and regex-source goldens).

//! The goldens of phase U6b (R38 section 12.1, done line "component, canonicalize and
//! regex-source goldens pass"): what ada v4.1.1 gives for the URLPattern constructor (the 8
//! components: type, pattern string, group names, exact value, regex source and flag), for
//! `exec` and `test`, for the 11 canonicalizers and for "process a URLPatternInit", on the
//! cases of `urlpatterntestdata.json` (read from the checkout, as every L1 file) and the
//! lists [`EXTRA_PATTERNS`], [`EXTRA_CANON`] and [`EXTRA_PROCESS`].
//!
//! ```text
//!  input                                       key            kinds
//!  the pattern of a data case                  w<case>        new calls cmp
//!  the inputs of a data case (exec, test)      w<case>.x      exec xcalls test tcalls
//!  a component value of a dict of a case       w<case>.p.<c>  canon-<name> (1 or 2)
//!    (p: the pattern, i: the inputs)           w<case>.i.<c>
//!  a dict of a case (an init)                  w<case>.p      proc-p proc-u
//!                                              w<case>.i
//!  EXTRA_PATTERNS: a pattern, its inputs       x<n>, x<n>.<m> as w<case>, w<case>.x
//!  EXTRA_CANON, EXTRA_PROCESS                  k<n>, r<n>     as w<case>.p.<c>, w<case>.p
//! ```
//!
//! A canonicalizer input or an init that came before is not taken again.
//!
//! **The regex engine F.** No regex runs here (R38 section 7, decision 5): the provider is
//! the fake engine F, written the same way in this test and in ada's driver. `create` always
//! succeeds and gives the next index; the answers come from `h`, the FNV-1a 64 hash of the
//! flag (`i` or `v`), the source, a 0 byte and the input: `is_match` is `h % 4 != 0`; `search`
//! gives none when that is false, else one value for each `(` byte of the source, the value
//! for `k` (from 0) being none when `h_k % 3 == 0` and else the first `(h_k >> 8) % (len + 1)`
//! bytes of the input, with `h_k = (h ^ (k + 1) * 0x9E3779B97F4A7C15) * 0x100000001b3`
//! (wrapping). So the lines show which components ask the engine, in which order, with which
//! source and input, and how a match result maps to the groups (the value count differs
//! from the name count on purpose: ada cuts the longer list).
//!
//! The kinds, as one line `<key> <kind> <text>` each in `pattern_compile.golden` (strings as
//! `escape_ascii` in quotes):
//!
//! - `new`: `ERR` (the type error), or `OK <ignore_case> <has_regexp_groups>` (0 or 1).
//! - `calls`, `xcalls`, `tcalls`: the engine calls of the constructor, of `exec` and of
//!   `test`: `C<index>"<source>"<i|v>`, `M<index>"<input>"<1|0>`, `S<index>"<input>"<n|N<count>>`
//!   words, or `-`.
//! - `cmp`: the 8 components in the URL order, ` | ` between: `<TYPE> "<pattern string>"
//!   [<the group names>] "<exact match value>" <"<regex source>"/<i|v> or ->`.
//! - `exec`: `-` (the pattern failed), `ERR`, `null`, or `in[<inputs>]` and the 8 component
//!   results `"<input>"{<name>=<"<value>" or undefined>,...}` (the names sorted: ada's groups
//!   are a hash map); an init input is `init(<the 8 fields> <baseURL>)`.
//! - `test`: `-`, `ERR`, `1` or `0`.
//! - `canon-<name>`: `ERR` or the result in quotes. The names: `protocol`, `username`,
//!   `password`, `hostname`, `ipv6` (canonicalize_ipv6_hostname), `port`, `portp`
//!   (canonicalize_port_with_protocol, with the dict's protocol), `pathname`, `opaque`
//!   (canonicalize_opaque_pathname), `search`, `hash`; a hostname value gets `hostname` and
//!   `ipv6`, a port `port` and `portp`, a pathname `pathname` and `opaque`.
//! - `proc-p`, `proc-u`: "process a URLPatternInit" as "pattern" (no start values) and as
//!   "url" (8 empty start values, as `exec` does): `ERR` or the 8 fields (`-` for one that
//!   does not exist).
//!
//! **The data cases as calls** (the JS form, WebIDL): a pattern `[]` is an empty init; `[s]`,
//! `[s, base]`, `[s, options]`, `[s, base, options]`; `[dict]`, `[dict, base]`,
//! `[dict, options]`; the case `[s, options, base]` is left out (a JS TypeError before the
//! constructor; ada's test leaves it out too). A dict's string members are the init (baseURL
//! too) and other members are not (so `[{ignoreCase: true}]` is an empty init with no
//! options, where ada's test reads options). The inputs: `[]` is an empty init, `[s]`,
//! `[s, base]`, `[dict]`, `[dict, base]`. A string with a lone surrogate is read as U+FFFD
//! (`utf8`), the path of a JS string.
//!
//! **No WPT text in the repo.** The text of a `w` line is `#` and the FNV-1a 64 hash of the
//! text (16 hex digits); the `x`, `k` and `r` lines keep the text (`pattern_syntax.rs`, the
//! same rule).
//!
//! **How the golden is made** (`PORT.md`, "The U6b goldens"): with
//! `EP9_URL_PATTERN_COMPILE_GOLDEN_LIST=<file>` the test writes the input list and checks
//! nothing: `<key>\tP\t<input>\t<base>\t<options>`, `<key>\tX\t<input>\t<base>` (on the
//! pattern of the P line before), `<key>\tC\t<name>\t<hex>\t<protocol>`, `<key>\tR\t<init>`,
//! where an input is `s:<hex>` or `i:<init>`, an init the 9 fields (the 8, then baseURL) with
//! `,` between, each `-` or the hex, a base `-` or the hex, the options `-`, `0` or `1`. A
//! driver on ada v4.1.1 (C++ with F, outside the repo: no C++ in the repo, plan 11 D9) prints
//! the lines; then the `w` texts are hashed.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::Path;

use super::json::Json;
use super::{read_array, utf8, wpt_dir};
use crate::error::ParseError;
use crate::pattern::canonicalize::{
    canonicalize_hash, canonicalize_hostname, canonicalize_ipv6_hostname,
    canonicalize_opaque_pathname, canonicalize_password, canonicalize_pathname, canonicalize_port,
    canonicalize_port_with_protocol, canonicalize_protocol, canonicalize_search,
    canonicalize_username,
};
use crate::pattern::component::{UrlPatternComponent, UrlPatternComponentType};
use crate::pattern::init::ProcessType;
use crate::pattern::{
    RegexProvider, UrlPattern, UrlPatternComponentResult, UrlPatternError, UrlPatternInit,
    UrlPatternInput, UrlPatternOptions, UrlPatternResult, UrlPatternResultInput,
};

/// The data file and its case count (each an object). A count that differs is a reader bug or
/// a new pin (route ADA-BUMP).
const DATA_FILE: (&str, usize) = ("urlpatterntestdata.json", 369);

/// The golden (module docs).
const GOLDEN: &str = include_str!("pattern_compile.golden");

/// The members of a URLPatternInit, in ada's order, then `baseURL`.
const MEMBERS: [&str; 9] = [
    "protocol", "username", "password", "hostname", "port", "pathname", "search", "hash", "baseURL",
];

/// An input of the extra lists: a string, or an init as its members.
#[derive(Clone, Copy, Debug)]
enum X {
    S(&'static [u8]),
    I(&'static [(&'static str, &'static [u8])]),
}

/// An extra pattern: the constructor's arguments, then the inputs of `exec` and `test`.
struct ExtraPattern {
    pattern: X,
    base: Option<&'static [u8]>,
    options: Option<bool>,
    inputs: &'static [(X, Option<&'static [u8]>)],
}

/// The base URL of most extra inputs.
const EX: Option<&[u8]> = Some(b"https://example.com");

/// The extra patterns (keys `x<n>`, their inputs `x<n>.<m>`): the K7 probes (`PORT.md`, "The
/// K7 lines"), the rules of `parse_url_pattern_impl` (no protocol and no base, an init with a
/// base, the default port, the IPv6 hostname, the options, the special scheme test of a
/// REGEXP protocol), the base URL steps of "process a URLPatternInit", and the input paths of
/// `exec` and `test` (no base, a base that does not parse, an init with a base, the `??` of a
/// search on a pattern that does not match it, the 3 component types that skip the regex).
const EXTRA_PATTERNS: &[ExtraPattern] = &[
    ExtraPattern {
        pattern: X::S(b"https://example.com/:id(\\d+)"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://example.com/123"), None),
            (X::S(b"https://example.com/abc?q#h"), None),
            (X::S(b"/123"), None),
            (X::S(b"/123"), EX),
            (X::S(b"/123"), Some(b"::")),
            (X::S(b"not a url"), None),
            (X::I(&[("pathname", b"/123")]), None),
            (X::I(&[("pathname", b"/1")]), EX),
            (X::I(&[]), None),
        ],
    },
    ExtraPattern {
        pattern: X::S(b"file://example.com:0/"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"file://example.com:0/"), None),
            (X::S(b"file://example.com/"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"file"), ("port", b"0")]),
        base: None,
        options: None,
        inputs: &[(X::I(&[("protocol", b"file"), ("port", b"0")]), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"http"), ("port", b"80")]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"http://x/"), None),
            (X::S(b"http://x:80/"), None),
            (X::S(b"http://x:8080/"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"https"), ("port", b"0443")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://x:443/"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b":")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://x/"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"::")]),
        base: None,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::S(b":"),
        base: EX,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"data"), ("pathname", b"//x/../y")]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"data://x/../y"), None),
            (
                X::I(&[("protocol", b"data"), ("pathname", b"//x/../y")]),
                None,
            ),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("search", b"q='x'")]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://example.com/?q='x'"), None),
            (X::I(&[("search", b"q='x'")]), None),
        ],
    },
    ExtraPattern {
        pattern: X::S(b"https://example.com/a\\\\b"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://example.com/a/b"), None),
            (X::S(b"https://example.com/a\\b"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[
            ("hostname", b"{-:e}?.example.com"),
            ("pathname", b"/a{/ab:id}?"),
        ]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://-x.example.com/a/abq"), None),
            (X::S(b"https://example.com/a"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("hostname", b"[\\:\\:AB\\::num]")]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"http://[::ab]/"), None),
            (X::S(b"http://[::ab:1]/"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("hostname", b"[::1]")]),
        base: None,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::S(b"https://example.com/foo"),
        base: None,
        options: Some(true),
        inputs: &[(X::S(b"https://example.com/FOO"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"/foo")]),
        base: None,
        options: Some(false),
        inputs: &[(X::S(b"https://example.com/foo"), None)],
    },
    ExtraPattern {
        pattern: X::S(b"/foo?q#h"),
        base: EX,
        options: Some(true),
        inputs: &[(X::S(b"https://example.com/foo?q#h"), None)],
    },
    ExtraPattern {
        pattern: X::S(b"*"),
        base: Some(b"https://example.com/a/b?c#d"),
        options: None,
        inputs: &[(X::S(b"https://example.com/a/x?c#d"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[
            ("pathname", b"foo"),
            ("baseURL", b"https://example.com/a/b"),
        ]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://example.com/a/foo"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[
            ("pathname", b"\\/foo"),
            ("baseURL", b"https://example.com/a/b"),
        ]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://example.com/foo"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"foo"), ("baseURL", b"data:text")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"data:foo"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("baseURL", b"https://x@example.com:8080/p?q#h")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://example.com:8080/p?q#h"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[
            ("protocol", b"https"),
            ("baseURL", b"https://example.com/p"),
        ]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://a.example/p"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("baseURL", b"not a url")]),
        base: None,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"/x")]),
        base: EX,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::S(b"/foo"),
        base: None,
        options: None,
        inputs: &[],
    },
    ExtraPattern {
        pattern: X::S(b"https://example.com:8080/*?*#*"),
        base: None,
        options: None,
        inputs: &[
            (X::I(&[("search", b"??x")]), None),
            (X::I(&[("hash", b"##x")]), None),
            (X::I(&[("search", b"?")]), None),
            (X::S(b"https://example.com:8080/a??x#y"), None),
            (X::S(b"https://example.com:8080/a?#"), None),
            (
                X::I(&[
                    ("protocol", b"https"),
                    ("hostname", b"example.com"),
                    ("port", b"8080"),
                    ("pathname", b"/a"),
                ]),
                None,
            ),
            (
                X::I(&[
                    ("pathname", b"a"),
                    ("baseURL", b"https://example.com:8080/b/c"),
                ]),
                None,
            ),
            (X::I(&[("hostname", b"a b")]), None),
        ],
    },
    ExtraPattern {
        pattern: X::S(b"(https|ftp)://example.com/x"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"ftp://example.com/x"), None),
            (X::S(b"https://example.com/x"), None),
        ],
    },
    ExtraPattern {
        pattern: X::S(b"*://example.com/:a+/:b*"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"wss://example.com/1/2/3"), None),
            (X::S(b"wss://example.com/1"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"(foo|bar)"), ("pathname", b"x/y")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"foo:x/y"), None), (X::S(b"bar://h/x/y"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b":x(.*)")]),
        base: None,
        options: None,
        inputs: &[
            (X::I(&[("pathname", b"/anything")]), None),
            (X::I(&[("pathname", b"")]), None),
        ],
    },
    ExtraPattern {
        pattern: X::S(b"https://example.com/:x(.*)"),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://example.com/a/b"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"*"), ("search", b""), ("hash", b"")]),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://example.com/a?"), None),
            (X::S(b"https://example.com/a?b"), None),
            (X::S(b"https://example.com/a#"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[
            ("port", b"(\\d+)"),
            ("username", b":u"),
            ("password", b":p"),
        ]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://u:x@example.com:99/"), None)],
    },
    ExtraPattern {
        pattern: X::S(b"https://example.com/caf\xc3\xa9"),
        base: None,
        options: None,
        inputs: &[
            (X::S(b"https://example.com/caf\xc3\xa9"), None),
            (X::S(b"https://example.com/caf%C3%A9"), None),
        ],
    },
    ExtraPattern {
        pattern: X::I(&[("hostname", b"*.example.com")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"https://a.b.example.com/"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("protocol", b"javascript"), ("pathname", b"*")]),
        base: None,
        options: None,
        inputs: &[(X::S(b"javascript:alert(1)"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"/(\\d+)/:n?"), ("search", b"a=:v")]),
        base: None,
        options: Some(true),
        inputs: &[(X::S(b"https://example.com/12/x?a=1"), None)],
    },
    ExtraPattern {
        pattern: X::S(b"http{s}?://example.com/"),
        base: None,
        options: None,
        inputs: &[(X::S(b"http://example.com/"), None)],
    },
    ExtraPattern {
        pattern: X::I(&[("pathname", b"/a/:b/:c?/*")]),
        base: None,
        options: None,
        inputs: &[(X::I(&[("pathname", b"/a/x/y/z/w")]), None)],
    },
    ExtraPattern {
        pattern: X::S(b"(a)://(b):(c)@(d):(1)/(e)x?(f)#(g)"),
        base: None,
        options: None,
        inputs: &[(X::S(b"a://b:c@d:1/ex?f#g"), None)],
    },
];

/// An extra canonicalizer input: the canonicalizer, the input, the protocol of `portp`.
type CanonInput = (&'static str, &'static [u8], Option<&'static [u8]>);

/// The key of a canonicalizer input taken: the canonicalizer, the input, the protocol.
type CanonKey = (&'static str, Vec<u8>, Option<Vec<u8>>);

/// The extra canonicalizer inputs (keys `k<n>`): the canonicalizer, the input, the protocol of
/// `portp`. The edges of each: the bare `:` (ada #1283), uppercase, a first byte that is not a
/// letter, non-ASCII; the IPv4 and IDNA forms; the leading zeros, the 5-digit compare, the
/// default ports and `fake`; the dot segments that leave less than the `/-` to cut, `\`, the
/// query and fragment delimiters in a path (ada #1313); the opaque path (ada #1351); `'` in a
/// search (ada #1351); tabs and newlines.
const EXTRA_CANON: &[CanonInput] = &[
    ("protocol", b":", None),
    ("protocol", b"::", None),
    ("protocol", b"HTTP:", None),
    ("protocol", b"a+b-c.d", None),
    ("protocol", b"1a", None),
    ("protocol", b"caf\xc3\xa9", None),
    ("username", b"a b:c/", None),
    ("password", b"p\xc3\xa9", None),
    ("hostname", b"0x7f.1", None),
    ("hostname", b"EXAMPLE.com", None),
    ("hostname", b"b\xc3\xbccher.de", None),
    ("hostname", b"xn--a", None),
    ("hostname", b"a b", None),
    ("hostname", b"1.2.3", None),
    ("hostname", b"999999999999", None),
    ("hostname", b"example.com.", None),
    ("hostname", b"%41", None),
    ("ipv6", b"[::AB]", None),
    ("ipv6", b"[::g]", None),
    ("ipv6", b"", None),
    ("port", b"0080", None),
    ("port", b"065535", None),
    ("port", b"065536", None),
    ("port", b"0000000000000", None),
    ("port", b"8\t0", None),
    ("port", b"80a", None),
    ("port", b"a80", None),
    ("port", b"\t", None),
    ("portp", b"80", Some(b"http")),
    ("portp", b"0080", Some(b"http:")),
    ("portp", b"443", Some(b"https")),
    ("portp", b"0", Some(b"file")),
    ("portp", b"80", None),
    ("portp", b"65536", Some(b"x")),
    ("portp", b"00000000065535", Some(b"ws")),
    ("portp", b"21x", Some(b"ftp")),
    ("pathname", b"/a?b#c", None),
    ("pathname", b"foo?bar", None),
    ("pathname", b"../..", None),
    ("pathname", b"a/../../b", None),
    ("pathname", b"/a\\b", None),
    ("pathname", b"/a/..\\b", None),
    ("pathname", b"/%2e/x", None),
    ("pathname", b"/caf\xc3\xa9", None),
    ("pathname", b"/.", None),
    ("pathname", b".", None),
    ("opaque", b"//x/../y", None),
    ("opaque", b"a b\t\xc3\xa9\x01", None),
    ("search", b"q='x'", None),
    ("search", b"?x", None),
    ("search", b"a b#\x7f", None),
    ("search", b"\t\n", None),
    ("hash", b"#h", None),
    ("hash", b"a`b c", None),
    ("hash", b"\xc3\xa9", None),
];

/// The extra inits of "process a URLPatternInit" (keys `r<n>`): the delimiters each step cuts,
/// the port and pathname steps with and without a protocol, and each condition of the base
/// URL steps (a member that stops the steps after it, an opaque base path, a base that does
/// not parse, the escape of the type "pattern").
const EXTRA_PROCESS: &[&[(&str, &[u8])]] = &[
    &[("protocol", b"https:")],
    &[("protocol", b"HTTPS")],
    &[("protocol", b":")],
    &[("protocol", b"::")],
    &[("search", b"??x")],
    &[("hash", b"##x")],
    &[("search", b"?")],
    &[("port", b"80"), ("protocol", b"http")],
    &[("port", b"80")],
    &[("port", b"0080"), ("protocol", b"https")],
    &[("port", b"x")],
    &[
        ("pathname", b"foo"),
        ("baseURL", b"https://example.com/a/b"),
    ],
    &[
        ("pathname", b"\\/foo"),
        ("baseURL", b"https://example.com/a/b"),
    ],
    &[
        ("pathname", b"{/foo"),
        ("baseURL", b"https://example.com/a/b"),
    ],
    &[("pathname", b"foo"), ("baseURL", b"data:text")],
    &[("pathname", b"foo"), ("baseURL", b"https://example.com")],
    &[("baseURL", b"https://x@example.com:8080/p?q#h")],
    &[("username", b"u"), ("baseURL", b"https://x@example.com/")],
    &[
        ("protocol", b"http"),
        ("baseURL", b"https://example.com/p?q#h"),
    ],
    &[
        ("hostname", b"h"),
        ("baseURL", b"https://example.com:1/p?q#h"),
    ],
    &[("port", b"1"), ("baseURL", b"https://example.com/p?q#h")],
    &[("search", b"s"), ("baseURL", b"https://example.com/p?q#h")],
    &[("hash", b"x"), ("baseURL", b"https://example.com/p?q#h")],
    &[("baseURL", b"not a url")],
    &[("baseURL", b"https://ex*mple.com/a+b(c)?d:e#{f}")],
    &[("pathname", b"/a b"), ("protocol", b"https")],
    &[("pathname", b"a b"), ("protocol", b"data")],
    &[("pathname", b"a b")],
    &[("hostname", b"EXAMPLE.com")],
    &[("hostname", b"a b")],
    &[("username", b"a b"), ("password", b"c d")],
];

/// One line of the input list (module docs).
enum Line {
    /// A constructor: the key, the input, the base, the options.
    Pattern(String, Spec, Option<Vec<u8>>, Option<bool>),
    /// `exec` and `test` on the pattern of the last `Pattern`: the key, the input, the base.
    Exec(String, Spec, Option<Vec<u8>>),
    /// A canonicalizer: the key, its name, the input, the protocol of `portp`.
    Canon(String, &'static str, Vec<u8>, Option<Vec<u8>>),
    /// "process a URLPatternInit": the key, the init.
    Process(String, UrlPatternInit),
}

/// An input: a string or an init.
#[derive(Clone, Debug)]
enum Spec {
    S(Vec<u8>),
    I(UrlPatternInit),
}

impl Spec {
    fn input(&self) -> UrlPatternInput<'_> {
        match self {
            Spec::S(s) => UrlPatternInput::String(s),
            Spec::I(init) => UrlPatternInput::Init(init),
        }
    }
}

/// The FNV-1a 64 hash of `bytes`, from `hash`.
fn fnv_from(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The FNV-1a 64 hash of `text`, as `#` and 16 hex digits (module docs).
fn fnv(text: &str) -> String {
    format!("#{:016x}", fnv_from(0xcbf2_9ce4_8422_2325, text.as_bytes()))
}

/// `bytes` in quotes, as `escape_ascii`.
fn q(bytes: &[u8]) -> String {
    format!("\"{}\"", bytes.escape_ascii())
}

/// The fake engine F (module docs), with the log of its calls.
#[derive(Default)]
struct Fake {
    /// The source and the flag of each regex, by index.
    sources: Vec<(Vec<u8>, bool)>,
    /// The calls since the last clear.
    log: Vec<String>,
}

impl Fake {
    /// `h` of the module docs for the regex `re` and `input`.
    fn key_hash(&self, re: usize, input: &str) -> (u64, &[u8]) {
        let (source, icase) = self
            .sources
            .get(re)
            .map(|(s, i)| (s.as_slice(), *i))
            .unwrap_or((b"", false));
        let mut h = fnv_from(0xcbf2_9ce4_8422_2325, if icase { b"i" } else { b"v" });
        h = fnv_from(h, source);
        h = fnv_from(h, &[0]);
        h = fnv_from(h, input.as_bytes());
        (h, source)
    }

    /// The log as a text, or `-`.
    fn take_log(&mut self) -> String {
        let text = if self.log.is_empty() {
            "-".to_string()
        } else {
            self.log.join(" ")
        };
        self.log.clear();
        text
    }
}

impl RegexProvider for Fake {
    type Regex = usize;
    type Error = Infallible;
    /// ada's form: the golden holds the regex of each component.
    const STEPS: bool = false;

    fn create(&mut self, pattern: &str, ignore_case: bool) -> Result<Option<usize>, Infallible> {
        let index = self.sources.len();
        self.log.push(format!(
            "C{index}{}{}",
            q(pattern.as_bytes()),
            if ignore_case { 'i' } else { 'v' }
        ));
        self.sources
            .push((pattern.as_bytes().to_vec(), ignore_case));
        Ok(Some(index))
    }

    fn search(
        &mut self,
        input: &str,
        re: &usize,
    ) -> Result<Option<Vec<Option<String>>>, Infallible> {
        let (h, source) = self.key_hash(*re, input);
        if h % 4 == 0 {
            self.log.push(format!("S{re}{}n", q(input.as_bytes())));
            return Ok(None);
        }
        let n = source.iter().filter(|&&c| c == b'(').count();
        let bytes = input.as_bytes();
        let values = (0..n as u64)
            .map(|k| {
                let hk = (h ^ (k + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    .wrapping_mul(0x0000_0100_0000_01b3);
                if hk % 3 == 0 {
                    return None;
                }
                let len = usize::try_from((hk >> 8) % (bytes.len() as u64 + 1)).unwrap_or(0);
                Some(String::from_utf8_lossy(bytes.get(..len).unwrap_or_default()).into_owned())
            })
            .collect();
        self.log.push(format!("S{re}{}N{n}", q(input.as_bytes())));
        Ok(Some(values))
    }

    fn is_match(&mut self, input: &str, re: &usize) -> Result<bool, Infallible> {
        let (h, _) = self.key_hash(*re, input);
        let matched = h % 4 != 0;
        self.log.push(format!(
            "M{re}{}{}",
            q(input.as_bytes()),
            if matched { '1' } else { '0' }
        ));
        Ok(matched)
    }
}

/// The 9 members of an init, in [`MEMBERS`] order.
fn members(init: &UrlPatternInit) -> [&Option<Vec<u8>>; 9] {
    [
        &init.protocol,
        &init.username,
        &init.password,
        &init.hostname,
        &init.port,
        &init.pathname,
        &init.search,
        &init.hash,
        &init.base_url,
    ]
}

/// The member `name` of `init`.
fn member_mut<'a>(init: &'a mut UrlPatternInit, name: &str) -> &'a mut Option<Vec<u8>> {
    match name {
        "protocol" => &mut init.protocol,
        "username" => &mut init.username,
        "password" => &mut init.password,
        "hostname" => &mut init.hostname,
        "port" => &mut init.port,
        "pathname" => &mut init.pathname,
        "search" => &mut init.search,
        "hash" => &mut init.hash,
        "baseURL" => &mut init.base_url,
        _ => panic!("no init member {name}"),
    }
}

/// The init of extra members.
fn init_of(pairs: &[(&str, &[u8])]) -> UrlPatternInit {
    let mut init = UrlPatternInit::default();
    for (name, value) in pairs {
        *member_mut(&mut init, name) = Some(value.to_vec());
    }
    init
}

/// The spec of an extra input.
fn spec_of(x: X) -> Spec {
    match x {
        X::S(s) => Spec::S(s.to_vec()),
        X::I(pairs) => Spec::I(init_of(pairs)),
    }
}

/// The 8 fields of an init (not baseURL): `-` or the value in quotes.
fn init_text(init: &UrlPatternInit) -> String {
    members(init)
        .iter()
        .take(8)
        .map(|v| v.as_deref().map_or_else(|| "-".to_string(), q))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The `cmp` text of one component.
fn cmp_text(c: &UrlPatternComponent<usize>, fake: &Fake) -> String {
    let ty = match c.component_type {
        UrlPatternComponentType::Empty => "EMPTY",
        UrlPatternComponentType::ExactMatch => "EXACT_MATCH",
        UrlPatternComponentType::FullWildcard => "FULL_WILDCARD",
        UrlPatternComponentType::Regexp => "REGEXP",
        UrlPatternComponentType::Steps => "STEPS",
    };
    let names: Vec<String> = c.group_name_list.iter().map(|n| q(n)).collect();
    let re = match c.regexp {
        None => "-".to_string(),
        Some(index) => match fake.sources.get(index) {
            Some((source, icase)) => format!("{}/{}", q(source), if *icase { 'i' } else { 'v' }),
            None => "?".to_string(),
        },
    };
    format!(
        "{ty} {} [{}] {} {re}",
        q(&c.pattern),
        names.join(","),
        q(&c.exact_match_value)
    )
}

/// The text of a component result (the names sorted, module docs).
fn component_result_text(c: &UrlPatternComponentResult) -> String {
    let mut groups: Vec<&(Vec<u8>, Option<Vec<u8>>)> = c.groups.iter().collect();
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    let groups: Vec<String> = groups
        .iter()
        .map(|(name, value)| {
            format!(
                "{}={}",
                name.escape_ascii(),
                value.as_deref().map_or_else(|| "undefined".to_string(), q)
            )
        })
        .collect();
    format!("{}{{{}}}", q(&c.input), groups.join(","))
}

/// The `exec` text of a result.
fn result_text(r: &UrlPatternResult) -> String {
    let inputs: Vec<String> = r
        .inputs
        .iter()
        .map(|input| match input {
            UrlPatternResultInput::String(s) => q(s),
            UrlPatternResultInput::Init(init) => format!(
                "init({} {})",
                init_text(init),
                init.base_url.as_deref().map_or_else(|| "-".to_string(), q)
            ),
        })
        .collect();
    let mut text = format!("in[{}]", inputs.join(","));
    for c in [
        &r.protocol,
        &r.username,
        &r.password,
        &r.hostname,
        &r.port,
        &r.pathname,
        &r.search,
        &r.hash,
    ] {
        text.push(' ');
        text.push_str(&component_result_text(c));
    }
    text
}

/// The canonicalizer `name` on `input` (module docs), as its `canon-<name>` text.
fn canon_text(name: &str, input: &[u8], protocol: Option<&[u8]>) -> String {
    let result = match name {
        "protocol" => canonicalize_protocol(input),
        "username" => canonicalize_username(input),
        "password" => canonicalize_password(input),
        "hostname" => canonicalize_hostname(input),
        "ipv6" => canonicalize_ipv6_hostname(input),
        "port" => canonicalize_port(input),
        "portp" => canonicalize_port_with_protocol(input, protocol.unwrap_or_default()),
        "pathname" => canonicalize_pathname(input),
        "opaque" => canonicalize_opaque_pathname(input),
        "search" => canonicalize_search(input),
        "hash" => canonicalize_hash(input),
        _ => panic!("no canonicalizer {name}"),
    };
    match result {
        Ok(v) => q(&v),
        Err(ParseError::Invalid) => "ERR".to_string(),
    }
}

/// The `proc-p` and `proc-u` texts of `init`.
fn process_texts(init: &UrlPatternInit) -> [String; 2] {
    let text = |r: Result<UrlPatternInit, ParseError>| match r {
        Ok(init) => init_text(&init),
        Err(ParseError::Invalid) => "ERR".to_string(),
    };
    [
        text(UrlPatternInit::process(
            init,
            ProcessType::Pattern,
            [None; 8],
        )),
        text(UrlPatternInit::process(
            init,
            ProcessType::Url,
            [Some(b"".as_slice()); 8],
        )),
    ]
}

/// The canonicalizers of the component `member` (module docs).
fn canon_names(member: &str) -> &'static [&'static str] {
    match member {
        "protocol" => &["protocol"],
        "username" => &["username"],
        "password" => &["password"],
        "hostname" => &["hostname", "ipv6"],
        "port" => &["port", "portp"],
        "pathname" => &["pathname", "opaque"],
        "search" => &["search"],
        "hash" => &["hash"],
        _ => &[],
    }
}

/// The init of a dict of the data file: its string members (module docs).
fn dict_init(dict: &Json) -> UrlPatternInit {
    let mut init = UrlPatternInit::default();
    for name in MEMBERS {
        if let Some(units) = dict.get(name).and_then(Json::as_units) {
            *member_mut(&mut init, name) = Some(utf8(units));
        }
    }
    init
}

/// The `ignoreCase` of an options dict.
fn dict_options(dict: &Json) -> bool {
    dict.get("ignoreCase")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// The constructor's arguments of a data case (module docs), or `None` for the case left out.
fn case_pattern(args: &[Json]) -> Option<(Spec, Option<Vec<u8>>, Option<bool>)> {
    let string = |j: &Json| j.as_units().map(utf8);
    match args {
        [] => Some((Spec::I(UrlPatternInit::default()), None, None)),
        [first, rest @ ..] => {
            let spec = match string(first) {
                Some(s) => Spec::S(s),
                None => Spec::I(dict_init(first)),
            };
            match rest {
                [] => Some((spec, None, None)),
                [second] => match string(second) {
                    Some(base) => Some((spec, Some(base), None)),
                    None => Some((spec, None, Some(dict_options(second)))),
                },
                [second, third] => {
                    let base = string(second)?;
                    if string(third).is_some() {
                        return None;
                    }
                    Some((spec, Some(base), Some(dict_options(third))))
                }
                _ => None,
            }
        }
    }
}

/// The input of `exec` and `test` of a data case (module docs).
fn case_input(args: &[Json]) -> (Spec, Option<Vec<u8>>) {
    let string = |j: &Json| j.as_units().map(utf8);
    let spec = match args.first() {
        None => Spec::I(UrlPatternInit::default()),
        Some(first) => match string(first) {
            Some(s) => Spec::S(s),
            None => Spec::I(dict_init(first)),
        },
    };
    (spec, args.get(1).and_then(string))
}

/// The lines of the input list (module docs), in order.
#[derive(Default)]
struct Lines {
    lines: Vec<Line>,
    seen_canon: HashSet<CanonKey>,
    seen_process: HashSet<Vec<Option<Vec<u8>>>>,
}

impl Lines {
    fn canon(&mut self, key: &str, member: &str, value: &[u8], protocol: Option<&[u8]>) {
        for &name in canon_names(member) {
            let protocol = (name == "portp")
                .then(|| protocol.map(<[u8]>::to_vec))
                .flatten();
            if self
                .seen_canon
                .insert((name, value.to_vec(), protocol.clone()))
            {
                self.lines
                    .push(Line::Canon(key.to_string(), name, value.to_vec(), protocol));
            }
        }
    }

    fn process(&mut self, key: &str, init: &UrlPatternInit) {
        let id: Vec<Option<Vec<u8>>> = members(init).iter().map(|v| (*v).clone()).collect();
        if self.seen_process.insert(id) {
            self.lines
                .push(Line::Process(key.to_string(), init.clone()));
        }
    }

    /// The canonicalizer and process lines of the init of a dict under `key`.
    fn dict(&mut self, key: &str, init: &UrlPatternInit) {
        let protocol = init.protocol.clone();
        for (name, value) in MEMBERS.iter().zip(members(init)).take(8) {
            if let Some(value) = value {
                self.canon(&format!("{key}.{name}"), name, value, protocol.as_deref());
            }
        }
        self.process(key, init);
    }
}

/// The lines of the extra lists.
fn extra_lines(lines: &mut Lines) {
    for (n, p) in EXTRA_PATTERNS.iter().enumerate() {
        lines.lines.push(Line::Pattern(
            format!("x{n}"),
            spec_of(p.pattern),
            p.base.map(<[u8]>::to_vec),
            p.options,
        ));
        for (m, (input, base)) in p.inputs.iter().enumerate() {
            lines.lines.push(Line::Exec(
                format!("x{n}.{m}"),
                spec_of(*input),
                base.map(<[u8]>::to_vec),
            ));
        }
    }
    for (n, (name, value, protocol)) in EXTRA_CANON.iter().enumerate() {
        let protocol = protocol.map(<[u8]>::to_vec);
        lines
            .seen_canon
            .insert((name, value.to_vec(), protocol.clone()));
        lines
            .lines
            .push(Line::Canon(format!("k{n}"), name, value.to_vec(), protocol));
    }
    for (n, pairs) in EXTRA_PROCESS.iter().enumerate() {
        lines.process(&format!("r{n}"), &init_of(pairs));
    }
}

/// The lines of the data file (module docs).
fn data_lines(dir: &Path, lines: &mut Lines) {
    let (file, count) = DATA_FILE;
    let cases = read_array(dir, file);
    assert_eq!(cases.len(), count, "{file}: the case count");
    for (i, case) in cases.iter().enumerate() {
        let args = case
            .get("pattern")
            .and_then(Json::as_array)
            .unwrap_or_else(|| panic!("{file} #{i}: no pattern array"));
        if let Some(first @ Json::Object(_)) = args.first() {
            lines.dict(&format!("w{i}.p"), &dict_init(first));
        }
        let inputs = case.get("inputs").and_then(Json::as_array);
        if let Some(first @ Json::Object(_)) = inputs.and_then(<[Json]>::first) {
            lines.dict(&format!("w{i}.i"), &dict_init(first));
        }
        let Some((spec, base, options)) = case_pattern(args) else {
            continue;
        };
        lines
            .lines
            .push(Line::Pattern(format!("w{i}"), spec, base, options));
        if let Some(inputs) = inputs {
            let (spec, base) = case_input(inputs);
            lines.lines.push(Line::Exec(format!("w{i}.x"), spec, base));
        }
    }
}

/// The hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An optional value as `-` or its hex.
fn opt_hex(v: Option<&[u8]>) -> String {
    v.map_or_else(|| "-".to_string(), hex)
}

/// An input as `s:<hex>` or `i:<init>`.
fn spec_text(spec: &Spec) -> String {
    match spec {
        Spec::S(s) => format!("s:{}", hex(s)),
        Spec::I(init) => format!("i:{}", init_hex(init)),
    }
}

/// The 9 fields of an init, `,` between.
fn init_hex(init: &UrlPatternInit) -> String {
    members(init)
        .iter()
        .map(|v| opt_hex(v.as_deref()))
        .collect::<Vec<_>>()
        .join(",")
}

/// The input list (module docs).
fn list_text(lines: &[Line]) -> String {
    let mut list = String::new();
    for line in lines {
        let _ = match line {
            Line::Pattern(key, spec, base, options) => writeln!(
                list,
                "{key}\tP\t{}\t{}\t{}",
                spec_text(spec),
                opt_hex(base.as_deref()),
                match options {
                    None => "-",
                    Some(true) => "1",
                    Some(false) => "0",
                }
            ),
            Line::Exec(key, spec, base) => writeln!(
                list,
                "{key}\tX\t{}\t{}",
                spec_text(spec),
                opt_hex(base.as_deref())
            ),
            Line::Canon(key, name, value, protocol) => writeln!(
                list,
                "{key}\tC\t{name}\t{}\t{}",
                hex(value),
                opt_hex(protocol.as_deref())
            ),
            Line::Process(key, init) => writeln!(list, "{key}\tR\t{}", init_hex(init)),
        };
    }
    list
}

/// The port's lines `(key, kind, text)` of the input list.
fn run(lines: &[Line]) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut push = |key: &str, kind: &str, text: String| {
        out.push((key.to_string(), kind.to_string(), text));
    };
    let mut current: Option<(UrlPattern<Fake>, Fake)> = None;
    for line in lines {
        match line {
            Line::Pattern(key, spec, base, options) => {
                let mut fake = Fake::default();
                let options = options.map(|ignore_case| UrlPatternOptions { ignore_case });
                let result =
                    UrlPattern::new(&mut fake, spec.input(), base.as_deref(), options.as_ref());
                let calls = fake.take_log();
                match result {
                    Err(UrlPatternError::Type) => {
                        push(key, "new", "ERR".to_string());
                        push(key, "calls", calls);
                        current = None;
                    }
                    Err(UrlPatternError::Regex(never)) => match never {},
                    Ok(pattern) => {
                        push(
                            key,
                            "new",
                            format!(
                                "OK {} {}",
                                u8::from(pattern.ignore_case()),
                                u8::from(pattern.has_regexp_groups())
                            ),
                        );
                        push(key, "calls", calls);
                        let cmp: Vec<String> = pattern
                            .components()
                            .iter()
                            .map(|c| cmp_text(c, &fake))
                            .collect();
                        push(key, "cmp", cmp.join(" | "));
                        current = Some((pattern, fake));
                    }
                }
            }
            Line::Exec(key, spec, base) => {
                let Some((pattern, fake)) = &mut current else {
                    for kind in ["exec", "xcalls", "test", "tcalls"] {
                        push(key, kind, "-".to_string());
                    }
                    continue;
                };
                let exec = match pattern.exec(fake, spec.input(), base.as_deref()) {
                    Err(UrlPatternError::Type) => "ERR".to_string(),
                    Err(UrlPatternError::Regex(never)) => match never {},
                    Ok(None) => "null".to_string(),
                    Ok(Some(result)) => result_text(&result),
                };
                push(key, "exec", exec);
                push(key, "xcalls", fake.take_log());
                let test = match pattern.test(fake, spec.input(), base.as_deref()) {
                    Err(UrlPatternError::Type) => "ERR".to_string(),
                    Err(UrlPatternError::Regex(never)) => match never {},
                    Ok(matched) => u8::from(matched).to_string(),
                };
                push(key, "test", test);
                push(key, "tcalls", fake.take_log());
            }
            Line::Canon(key, name, value, protocol) => {
                push(
                    key,
                    &format!("canon-{name}"),
                    canon_text(name, value, protocol.as_deref()),
                );
            }
            Line::Process(key, init) => {
                let [p, u] = process_texts(init);
                push(key, "proc-p", p);
                push(key, "proc-u", u);
            }
        }
    }
    out
}

/// The golden: for each key, its kinds and texts, and the keys in file order.
fn read_golden() -> (Vec<String>, BTreeMap<String, BTreeMap<String, String>>) {
    let mut order = Vec::new();
    let mut golden: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (n, line) in GOLDEN.lines().enumerate() {
        if line.starts_with("# ") {
            continue;
        }
        let mut words = line.splitn(3, ' ');
        let (Some(key), Some(kind), Some(text)) = (words.next(), words.next(), words.next()) else {
            panic!("pattern_compile.golden:{}: not `key kind text`", n + 1);
        };
        let kinds = golden.entry(key.to_string()).or_insert_with(|| {
            order.push(key.to_string());
            BTreeMap::new()
        });
        let old = kinds.insert(kind.to_string(), text.to_string());
        assert!(
            old.is_none(),
            "pattern_compile.golden:{}: a repeated line",
            n + 1
        );
    }
    (order, golden)
}

/// The goldens (module docs): every port line against ada's, and every golden line checked.
#[test]
fn pattern_compile_goldens() {
    let mut lines = Lines::default();
    extra_lines(&mut lines);
    let dir = wpt_dir("pattern_compile_goldens");
    if let Some(dir) = &dir {
        data_lines(dir, &mut lines);
    }
    if let Ok(path) = std::env::var("EP9_URL_PATTERN_COMPILE_GOLDEN_LIST") {
        assert!(dir.is_some(), "the input list needs the data file");
        std::fs::write(&path, list_text(&lines.lines))
            .unwrap_or_else(|e| panic!("write {path}: {e}"));
        println!(
            "pattern_compile_goldens: wrote {} lines, checked nothing",
            lines.lines.len()
        );
        return;
    }

    let (order, golden) = read_golden();
    let ours = run(&lines.lines);
    let mut failures = Vec::new();
    let mut checked: BTreeSet<(String, String)> = BTreeSet::new();
    for (key, kind, text) in &ours {
        checked.insert((key.clone(), kind.clone()));
        let Some(theirs) = golden.get(key).and_then(|kinds| kinds.get(kind)) else {
            failures.push(format!("{key} {kind}: no golden line"));
            continue;
        };
        let same = match theirs.strip_prefix('#') {
            Some(_) => fnv(text) == *theirs,
            None => text == theirs,
        };
        if !same {
            failures.push(format!("{key} {kind}: port {text}\n    ada  {theirs}"));
        }
    }
    // Every golden line of the inputs that ran was checked (no `w` keys without the data).
    for key in &order {
        if dir.is_none() && key.starts_with('w') {
            continue;
        }
        for kind in golden.get(key).map(BTreeMap::keys).into_iter().flatten() {
            if !checked.contains(&(key.clone(), kind.clone())) {
                failures.push(format!(
                    "{key} {kind}: a golden line the port has no line for"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} golden lines differ or are missing:\n{}",
        failures.len(),
        ours.len(),
        failures
            .iter()
            .take(40)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    );
    // The goldens hold every kind of line: a data file read that finds nothing passes no line
    // of it.
    let floor = if dir.is_some() { 3_000 } else { 400 };
    assert!(ours.len() > floor, "{} golden lines", ours.len());
    println!(
        "pattern_compile_goldens: {} lines equal ({} keys)",
        ours.len(),
        order.len()
    );
}

/// The golden form of the texts on small cases: a check of the printers and of F.
#[test]
fn golden_text_forms() {
    let mut fake = Fake::default();
    let pattern = UrlPattern::new(
        &mut fake,
        UrlPatternInput::String(b"https://example.com/:id(\\d+)"),
        None,
        None,
    )
    .unwrap_or_else(|_| panic!("the pattern parses"));
    assert_eq!(fake.take_log(), "C0\"^(?:\\\\/(\\\\d+))$\"v");
    let cmp: Vec<String> = pattern
        .components()
        .iter()
        .map(|c| cmp_text(c, &fake))
        .collect();
    assert_eq!(
        cmp.get(5).map(String::as_str),
        Some("REGEXP \"/:id(\\\\d+)\" [\"id\"] \"\" \"^(?:\\\\/(\\\\d+))$\"/v")
    );
    assert_eq!(
        cmp.first().map(String::as_str),
        Some("EXACT_MATCH \"https\" [] \"https\" -")
    );
    let result = pattern
        .exec(
            &mut fake,
            UrlPatternInput::String(b"https://example.com/123"),
            None,
        )
        .unwrap_or_else(|never| match never {
            UrlPatternError::Type => panic!("no type error"),
            UrlPatternError::Regex(never) => match never {},
        });
    assert_eq!(
        result.as_ref().map(result_text).as_deref(),
        Some(
            "in[\"https://example.com/123\"] \"https\"{} \"\"{0=\"\"} \"\"{0=\"\"} \
             \"example.com\"{} \"\"{} \"/123\"{id=undefined} \"\"{0=\"\"} \"\"{0=\"\"}"
        )
    );
    assert_eq!(fake.take_log(), "S0\"/123\"N2");
    assert_eq!(canon_text("port", b"0080", None), "\"80\"");
    assert_eq!(canon_text("protocol", b":", None), "ERR");
    let [p, u] = process_texts(&init_of(&[
        ("pathname", b"foo"),
        ("baseURL", b"https://example.com/a/b"),
    ]));
    assert_eq!(p, "\"https\" - - \"example.com\" \"\" \"/a/foo\" - -");
    assert_eq!(
        u,
        "\"https\" \"\" \"\" \"example.com\" \"\" \"/a/foo\" \"\" \"\""
    );
    assert_eq!(fnv(""), "#cbf29ce484222325");
}
