// ep9 code, not ported from ada-url (R38 section 9.4: the differential tool, port side).

//! `urldiff`: the port side of the differential runs of R38 section 9.4. Lines in, lines out:
//! one output line per input line, so 2 runs compare with `diff` (or `tools/url-ref/run-b.py`).
//! The other sides speak the same protocol: `tools/url-ref/ada_ref.c` (ada's C API, run (b))
//! and, from phase U3, `tools/url-ref/node_ref.mjs` (run (a)). Not a test: CI never runs it.
//!
//! ```text
//!  cargo run --release --example urldiff -- [url | to-ascii | to-unicode] [--hex] < in.jsonl
//!
//!  input line   a JSON string "..." (the input), or in url mode a JSON array of 2 strings
//!               ["input", "base"]; \uXXXX escapes keep tabs, LF, CR and lone surrogates;
//!               the strings are UTF-16 units, made UTF-8 by transcode::utf16_to_utf8_lossy
//!               (a lone surrogate becomes U+FFFD: the path of a JS string, R38 section 5.1)
//!  --hex        print the UTF-8 of each input instead (lowercase hex; a base after one
//!               space): the input lines of ada_ref, so both sides read the same bytes
//!  url          "ok <href> <9 numbers>" or "fail"; the numbers: protocol_end, username_end,
//!               host_start, host_end, port, pathname_start, search_start, hash_start (an
//!               omitted one is 4294967295) and the scheme type (ada's values)
//!  to-ascii     idna::to_ascii, ada's string form: the result, or "" for a failure
//!  to-unicode   idna::to_unicode
//!               both printed in quotes; a byte outside 0x21..=0x7E, '"' and '\' as \xHH
//! ```
//!
//! A line that is not one of these forms stops the run (exit 2, its line number on stderr).
//! Setter chains come with phase U3.
#![forbid(unsafe_code)]

use std::io::{self, BufRead, BufWriter, Write};
use std::process::ExitCode;

use ep9_url::idna::{to_ascii, to_unicode};
use ep9_url::transcode::utf16_to_utf8_lossy;

/// The JSON reader of the L1 data tests (strings as UTF-16 units).
#[path = "../tests/support/json.rs"]
#[allow(
    dead_code,
    reason = "the tool reads strings and arrays only; the reader also serves the tests"
)]
mod json;

use json::Json;

const USAGE: &str = "usage: urldiff [url | to-ascii | to-unicode] [--hex] < JSON lines";

/// What the tool runs on each line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Url,
    ToAscii,
    ToUnicode,
}

fn main() -> ExitCode {
    let (mut mode, mut hex) = (Mode::Url, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "url" => mode = Mode::Url,
            "to-ascii" => mode = Mode::ToAscii,
            "to-unicode" => mode = Mode::ToUnicode,
            "--hex" => hex = true,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    match run(mode, hex) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("urldiff: {why}");
            ExitCode::from(2)
        }
    }
}

/// Reads stdin line by line and writes one line per input line.
fn run(mode: Mode, hex: bool) -> Result<(), String> {
    let mut out = BufWriter::new(io::stdout().lock());
    for (index, line) in io::stdin().lock().split(b'\n').enumerate() {
        let number = index + 1;
        let line = line.map_err(|e| format!("line {number}: {e}"))?;
        let line = line.strip_suffix(b"\r").unwrap_or(&line);
        let fields = fields(line, mode).ok_or_else(|| format!("line {number}: {USAGE}"))?;
        let text = if hex {
            fields
                .iter()
                .map(|f| to_hex(f))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            answer(mode, &fields)
        };
        writeln!(out, "{text}").map_err(|e| format!("line {number}: {e}"))?;
    }
    out.flush().map_err(|e| e.to_string())
}

/// The UTF-8 inputs of one line: the input, and in url mode maybe a base.
fn fields(line: &[u8], mode: Mode) -> Option<Vec<Vec<u8>>> {
    let utf8 = |units: &[u16]| {
        let mut out = Vec::new();
        utf16_to_utf8_lossy(units, &mut out);
        out
    };
    match json::parse(line).ok()? {
        Json::String(units) => Some(vec![utf8(&units)]),
        Json::Array(items) if mode == Mode::Url && items.len() == 2 => {
            items.iter().map(|item| item.as_units().map(utf8)).collect()
        }
        _ => None,
    }
}

/// The output line of one input (module docs).
fn answer(mode: Mode, fields: &[Vec<u8>]) -> String {
    let input = fields.first().map(Vec::as_slice).unwrap_or_default();
    match mode {
        Mode::Url => {
            let base = match fields.get(1) {
                Some(text) => match ep9_url::parse(text, None) {
                    Ok(base) => Some(base),
                    Err(_) => return "fail".to_string(),
                },
                None => None,
            };
            match ep9_url::parse(input, base.as_ref()) {
                Ok(url) => {
                    let c = url.components();
                    format!(
                        "ok {} {} {} {} {} {} {} {} {} {}",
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
                Err(_) => "fail".to_string(),
            }
        }
        Mode::ToAscii => quoted(to_ascii(input).unwrap_or_default().as_bytes()),
        // The input is UTF-8 (the transcoder's output), so the lossy form is the input.
        Mode::ToUnicode => quoted(to_unicode(&String::from_utf8_lossy(input)).as_bytes()),
    }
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
