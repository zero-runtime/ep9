// ep9 code, not ported from ada-url (R38 section 9.4: the differential tool, port side).

//! `urldiff`: the port side of the differential runs of R38 section 9.4. Lines in, lines out:
//! one output line per input line, so 2 runs compare with `diff` (or `tools/url-ref/run-b.py`,
//! `tools/url-ref/run-chains.py`). The other sides speak the same protocol:
//! `tools/url-ref/ada_ref.c` (ada's C API, run (b)) and `tools/url-ref/node_ref.mjs` (node's
//! `new URL`, run (a)). Not a test: CI never runs it.
//!
//! ```text
//!  cargo run --release --example urldiff -- [url | setters | to-ascii | to-unicode] [--hex]
//!      [--reparse] < in.jsonl
//!
//!  input line   a JSON string "..." (the input), or in url mode a JSON array of 2 strings
//!               ["input", "base"]; \uXXXX escapes keep tabs, LF, CR and lone surrogates;
//!               the strings are UTF-16 units, made UTF-8 by transcode::utf16_to_utf8_lossy
//!               (a lone surrogate becomes U+FFFD: the path of a JS string, R38 section 5.1)
//!               setters mode: a JSON object {"input": s, "base": s or null, "limit": n,
//!               "setters": [[name, value], ...]} (base and limit may be left out; name =
//!               href, protocol, username, password, host, hostname, port, pathname, search
//!               or hash): the setter chain on the URL that input and base give, with the
//!               length limit n (Options::max_input_length; default u32::MAX)
//!  --hex        print the UTF-8 of each input instead (lowercase hex; a base after one
//!               space): the input lines of ada_ref, so both sides read the same bytes;
//!               setters mode: "<input> <base or -> <limit or -> <name>=<value> ..." (each
//!               string as hex)
//!  url          "ok <href> <9 numbers>" or "fail"; the numbers: protocol_end, username_end,
//!               host_start, host_end, port, pathname_start, search_start, hash_start (an
//!               omitted one is 4294967295) and the scheme type (ada's values)
//!  setters      "fail" (the base or the input does not parse), or the url line of the URL
//!               before the first setter, then for each setter a tab, one character and the
//!               url words of the URL after it: "ok <href> <9 numbers>\t<r> <href> <9
//!               numbers>...", r = t (it gave true), f (false) or - (search and hash give
//!               nothing); an href never holds a tab (the parser drops tabs, and the
//!               serializer percent-encodes the other C0 controls)
//!  --reparse    setters mode in node's form (node v26.14.0 src/node_url.cc:482-565, the
//!               binding of the URL setters): each setter runs on the href parsed again (no
//!               base, the same limit), and the URL takes that result only when the setter
//!               gives true (search and hash: always); on an href that does not parse again a
//!               setter gives false (search and hash: -) and the URL stays (for compare.mjs
//!               --port-node-form); the same answer form
//!  to-ascii     idna::to_ascii, ada's string form: the result, or "" for a failure
//!  to-unicode   idna::to_unicode
//!               both printed in quotes; a byte outside 0x21..=0x7E, '"' and '\' as \xHH
//!  --simd-report  print ep9_url::simd::report() (the body of each SIMD table that this
//!               process picks, after EP9_SIMD) and stop: run (b) with each body forced
//!               keeps the line (tools/url-ref/README.md)
//! ```
//!
//! A line that is not one of these forms stops the run (exit 2, its line number on stderr).
#![forbid(unsafe_code)]

use std::io::{self, BufRead, BufWriter, Write};
use std::process::ExitCode;

use ep9_url::idna::{to_ascii, to_unicode};
use ep9_url::transcode::utf16_to_utf8_lossy;
use ep9_url::{Options, Url, parse_with};

/// The JSON reader of the L1 data tests (strings as UTF-16 units).
#[path = "../tests/support/json.rs"]
#[allow(
    dead_code,
    reason = "the tool reads strings, arrays, objects and numbers; the reader also serves the tests"
)]
mod json;

use json::Json;

const USAGE: &str = "usage: urldiff [url | setters | to-ascii | to-unicode] [--hex] [--reparse] < JSON lines | urldiff --simd-report";

/// The setters of a chain: the URL Standard attributes with a setter.
const SETTERS: [&str; 10] = [
    "href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search",
    "hash",
];

/// What the tool runs on each line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Url,
    Setters,
    ToAscii,
    ToUnicode,
}

/// One input line, as UTF-8.
enum Line {
    /// The input, and in url mode maybe a base.
    Plain(Vec<Vec<u8>>),
    /// A setter chain (setters mode).
    Chain(Chain),
}

/// A setter chain: the URL of input and base under the limit, then each setter in order.
struct Chain {
    input: Vec<u8>,
    base: Option<Vec<u8>>,
    limit: Option<u32>,
    /// The index of each setter in `SETTERS`, and its value.
    setters: Vec<(usize, Vec<u8>)>,
}

fn main() -> ExitCode {
    let (mut mode, mut hex, mut reparse) = (Mode::Url, false, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "url" => mode = Mode::Url,
            "setters" => mode = Mode::Setters,
            "to-ascii" => mode = Mode::ToAscii,
            "to-unicode" => mode = Mode::ToUnicode,
            "--hex" => hex = true,
            "--reparse" => reparse = true,
            "--simd-report" => {
                println!("{}", ep9_url::simd::report());
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    if reparse && mode != Mode::Setters {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    match run(mode, hex, reparse) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("urldiff: {why}");
            ExitCode::from(2)
        }
    }
}

/// Reads stdin line by line and writes one line per input line.
fn run(mode: Mode, hex: bool, reparse: bool) -> Result<(), String> {
    let mut out = BufWriter::new(io::stdout().lock());
    for (index, line) in io::stdin().lock().split(b'\n').enumerate() {
        let number = index + 1;
        let line = line.map_err(|e| format!("line {number}: {e}"))?;
        let line = line.strip_suffix(b"\r").unwrap_or(&line);
        let parsed = read_line(line, mode).ok_or_else(|| format!("line {number}: {USAGE}"))?;
        let text = match (&parsed, hex) {
            (Line::Plain(fields), true) => fields
                .iter()
                .map(|f| to_hex(f))
                .collect::<Vec<_>>()
                .join(" "),
            (Line::Plain(fields), false) => answer(mode, fields),
            (Line::Chain(chain), true) => chain_hex(chain),
            (Line::Chain(chain), false) => chain_answer(chain, reparse),
        };
        writeln!(out, "{text}").map_err(|e| format!("line {number}: {e}"))?;
    }
    out.flush().map_err(|e| e.to_string())
}

/// UTF-16 units as UTF-8 (`transcode::utf16_to_utf8_lossy`).
fn utf8(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    utf16_to_utf8_lossy(units, &mut out);
    out
}

/// One input line (module docs), or `None` when it is not in the form of the mode.
fn read_line(line: &[u8], mode: Mode) -> Option<Line> {
    let json = json::parse(line).ok()?;
    match (mode, json) {
        (Mode::Setters, json @ Json::Object(_)) => read_chain(&json).map(Line::Chain),
        (Mode::Setters, _) => None,
        (_, Json::String(units)) => Some(Line::Plain(vec![utf8(&units)])),
        (Mode::Url, Json::Array(items)) if items.len() == 2 => items
            .iter()
            .map(|item| item.as_units().map(utf8))
            .collect::<Option<Vec<_>>>()
            .map(Line::Plain),
        _ => None,
    }
}

/// The chain of a setters-mode object, or `None` when a member is not in the form.
fn read_chain(json: &Json) -> Option<Chain> {
    let Json::Object(members) = json else {
        return None;
    };
    let known = ["input", "base", "limit", "setters"];
    if members.iter().any(|(key, _)| {
        !known
            .iter()
            .any(|k| key.iter().copied().eq(k.encode_utf16()))
    }) {
        return None;
    }
    let input = utf8(json.get("input")?.as_units()?);
    let base = match json.get("base") {
        None | Some(Json::Null) => None,
        Some(value) => Some(utf8(value.as_units()?)),
    };
    let limit = match json.get("limit") {
        None | Some(Json::Null) => None,
        Some(Json::Number(text)) => Some(text.parse::<u32>().ok()?),
        Some(_) => return None,
    };
    let mut setters = Vec::new();
    for step in json.get("setters")?.as_array()? {
        let [name, value] = step.as_array()? else {
            return None;
        };
        let name = String::from_utf16(name.as_units()?).ok()?;
        let which = SETTERS.iter().position(|s| *s == name)?;
        setters.push((which, utf8(value.as_units()?)));
    }
    Some(Chain {
        input,
        base,
        limit,
        setters,
    })
}

/// The output line of one input (module docs).
fn answer(mode: Mode, fields: &[Vec<u8>]) -> String {
    let input = fields.first().map(Vec::as_slice).unwrap_or_default();
    match mode {
        Mode::Url | Mode::Setters => {
            let base = match fields.get(1) {
                Some(text) => match ep9_url::parse(text, None) {
                    Ok(base) => Some(base),
                    Err(_) => return "fail".to_string(),
                },
                None => None,
            };
            match ep9_url::parse(input, base.as_ref()) {
                Ok(url) => format!("ok {}", url_words(&url)),
                Err(_) => "fail".to_string(),
            }
        }
        Mode::ToAscii => quoted(to_ascii(input).unwrap_or_default().as_bytes()),
        // The input is UTF-8 (the transcoder's output), so the lossy form is the input.
        Mode::ToUnicode => quoted(to_unicode(&String::from_utf8_lossy(input)).as_bytes()),
    }
}

/// The href and the 9 numbers of a URL (module docs).
fn url_words(url: &Url) -> String {
    let c = url.components();
    format!(
        "{} {} {} {} {} {} {} {} {} {}",
        url.href(),
        c.protocol_end,
        c.username_end,
        c.host_start,
        c.host_end,
        c.port,
        c.pathname_start,
        c.search_start,
        c.hash_start,
        url.scheme_type() as u8
    )
}

/// The output line of a setter chain (module docs); `reparse`: node's form.
fn chain_answer(chain: &Chain, reparse: bool) -> String {
    let options = chain.limit.map_or_else(Options::default, |limit| Options {
        max_input_length: limit,
    });
    let base = match &chain.base {
        Some(text) => match parse_with(text, None, &options) {
            Ok(base) => Some(base),
            Err(_) => return "fail".to_string(),
        },
        None => None,
    };
    let Ok(mut url) = parse_with(&chain.input, base.as_ref(), &options) else {
        return "fail".to_string();
    };
    // The URL before the first setter, then the URL after each setter (module docs).
    let mut out = format!("ok {}", url_words(&url));
    for (which, value) in &chain.setters {
        let given = if reparse {
            // node's form: the setter runs on the href parsed again; the URL takes the result
            // only when the setter gives true (search and hash always), else it stays as it was.
            match parse_with(url.as_bytes(), None, &options) {
                Ok(mut again) => {
                    let given = run_setter(&mut again, *which, value);
                    if given != Some(false) {
                        url = again;
                    }
                    given
                }
                Err(_) => (*which < 8).then_some(false),
            }
        } else {
            run_setter(&mut url, *which, value)
        };
        let mark = match given {
            Some(true) => 't',
            Some(false) => 'f',
            None => '-',
        };
        out.push_str(&format!("\t{mark} {}", url_words(&url)));
    }
    out
}

/// One setter on a URL: what it gives (search and hash give nothing: `None`).
fn run_setter(url: &mut Url, which: usize, value: &[u8]) -> Option<bool> {
    match SETTERS.get(which).copied().unwrap_or_default() {
        "href" => Some(url.set_href(value)),
        "protocol" => Some(url.set_protocol(value)),
        "username" => Some(url.set_username(value)),
        "password" => Some(url.set_password(value)),
        "host" => Some(url.set_host(value)),
        "hostname" => Some(url.set_hostname(value)),
        "port" => Some(url.set_port(value)),
        "pathname" => Some(url.set_pathname(value)),
        "search" => {
            url.set_search(value);
            None
        }
        _ => {
            url.set_hash(value);
            None
        }
    }
}

/// The hex line of a setter chain for ada_ref (module docs).
fn chain_hex(chain: &Chain) -> String {
    let mut words = vec![
        to_hex(&chain.input),
        chain
            .base
            .as_deref()
            .map_or_else(|| "-".to_string(), to_hex),
        chain
            .limit
            .map_or_else(|| "-".to_string(), |limit| limit.to_string()),
    ];
    for (which, value) in &chain.setters {
        let name = SETTERS.get(*which).copied().unwrap_or_default();
        words.push(format!("{name}={}", to_hex(value)));
    }
    words.join(" ")
}

/// `bytes` in quotes: 0x21..=0x7E as they are except '"' and '\', every other byte as \xHH.
fn quoted(bytes: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in bytes {
        if (0x21..=0x7E).contains(&b) && b != b'"' && b != b'\\' {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("\\x{b:02X}"));
        }
    }
    out.push('"');
    out
}

/// `bytes` as lowercase hex.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
