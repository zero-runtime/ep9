// ep9 code, not ported from ada-url (R38 section 10.3: the speed read, port side).

//! `urlbench`: the port side of the speed read of R38 section 10 (aim S-A: `ep9_url::parse`
//! time per URL against ada C++; phase U5c). `tools/url-ref/ada_ref.c bench` runs the same
//! loop on ada's C API, and `tools/url-ref/speed.mjs` runs both in paired rounds on the VM.
//! Never on the Mac for a number, and not a test: CI builds it (`cargo test` builds the
//! examples) and never runs it. Its own unit tests: `cargo test --example urlbench`.
//!
//! ```text
//!  urlbench sets [--ada DIR] [--dataset DIR] --out DIR
//!      writes the data sets of R38 section 10.2 into DIR (never into the repo):
//!        ds1.hex   DS1: out.txt of the url-dataset checkout (default third_party/bench-url-dataset,
//!                  the pin third_party/bench-url-dataset.commit), cut as ada's benchmarks cut a
//!                  file (benchmarks/benchmark_header.h split_string): split at LF, the C
//!                  isspace bytes trimmed at both ends, empty lines dropped
//!        ds2.hex   DS2: the valid cases of tests/wpt/urltestdata.json of the ada checkout
//!                  (default third_party/ada-url, the pin v4.1.1): no "failure", with the base
//!        ds3.hex   DS3: the list url_examples of benchmarks/bbc_bench.cpp (9 URLs)
//!        ds4.hex   DS4: the list url_examples_default of benchmarks/bench.cpp (11 URLs)
//!        ds1.txt   the DS1 lines as text, one per line (the list of tools/url-ref/url-new.js)
//!        sets.tsv  id, file, urls, bytes, entries with a base (one line per set)
//!      a .hex line: the UTF-8 of the input as lowercase hex, then a space and the base the same
//!      way when the entry has one (the url input lines of urldiff --hex and ada_ref)
//!  urlbench run <passes> <warmup> < set.hex
//!      reads the set, parses every entry once (the check pass), then <warmup> passes, then
//!      <passes> timed passes (std::time::Instant); every pass must give the check values.
//!      One line out:
//!        URLBENCH impl=ep9_url urls=N bytes=B passes=P warmup=W ok=K hrefbytes=H ns=T
//!      N entries; B their bytes (input and base); K the entries that parse and H the bytes of
//!      their hrefs, in one pass; T the nanoseconds of the P timed passes. The SIMD report line
//!      goes to stderr.
//!  urlbench --simd-report
//!      the line of ep9_url::simd::report() (the body of each SIMD table)
//! ```
//!
//! One entry is one parse, as ada's `ada_parse`; an entry with a base parses the base and then
//! the input against it, as ada's `ada_parse_with_base` (a base that does not parse fails the
//! entry). Each entry's result goes into one heap object (one `Box`, under `black_box`), for a
//! failure too, as `ada_parse` puts it in `new ada::result` and `ada_free` deletes it: the S-A
//! loops on both sides hold one heap result object per entry (ada's C API form). A line that
//! is not in its form stops the run (exit 2, its line number on stderr).
#![forbid(unsafe_code)]

use std::hint::black_box;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use ep9_url::transcode::utf16_to_utf8_lossy;

/// The JSON reader of the L1 data tests (strings as UTF-16 units).
#[path = "../tests/support/json.rs"]
#[allow(
    dead_code,
    reason = "the tool reads arrays, objects, strings and bools; the reader also serves the tests"
)]
mod json;

use json::Json;

const USAGE: &str = "usage: urlbench sets [--ada DIR] [--dataset DIR] --out DIR | urlbench run <passes> <warmup> < set.hex | urlbench --simd-report";

/// The C++ lists of DS3 and DS4: the file in the ada checkout, the array name and the count of
/// URLs at the pin (a guard on the literal reader).
const CPP_SETS: [(&str, &str, &str, usize); 2] = [
    ("ds3", "benchmarks/bbc_bench.cpp", "url_examples", 9),
    ("ds4", "benchmarks/bench.cpp", "url_examples_default", 11),
];

/// One parse of the set: the input, and the base it is parsed against.
struct Entry {
    input: Vec<u8>,
    base: Option<Vec<u8>>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("sets") => sets(args.get(1..).unwrap_or_default()),
        Some("run") => run(args.get(1..).unwrap_or_default()),
        Some("--simd-report") if args.len() == 1 => {
            println!("{}", ep9_url::simd::report());
            Ok(())
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("urlbench: {why}");
            ExitCode::from(2)
        }
    }
}

// ---- urlbench sets ----

/// `urlbench sets`: reads the 4 data sets and writes their files (module docs).
fn sets(args: &[String]) -> Result<(), String> {
    let third_party = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party");
    let mut ada = third_party.join("ada-url");
    let mut dataset = third_party.join("bench-url-dataset");
    let mut out: Option<PathBuf> = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or_else(|| USAGE.to_string())?;
        match flag.as_str() {
            "--ada" => ada = PathBuf::from(value),
            "--dataset" => dataset = PathBuf::from(value),
            "--out" => out = Some(PathBuf::from(value)),
            _ => return Err(USAGE.to_string()),
        }
    }
    let out = out.ok_or_else(|| USAGE.to_string())?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;

    let ds1 = dataset_lines(&read(&dataset.join("out.txt"))?);
    let mut list = Vec::new();
    for line in &ds1 {
        list.extend_from_slice(line);
        list.push(b'\n');
    }
    write(&out.join("ds1.txt"), &list)?;
    let mut sets: Vec<(&str, Vec<Entry>)> = vec![(
        "ds1",
        ds1.into_iter()
            .map(|input| Entry { input, base: None })
            .collect(),
    )];
    sets.push((
        "ds2",
        urltestdata_valid(&read(&ada.join("tests/wpt/urltestdata.json"))?)?,
    ));
    for (id, file, name, count) in CPP_SETS {
        let urls = cpp_list(&read(&ada.join(file))?, name)?;
        if urls.len() != count {
            return Err(format!(
                "{file}: the list {name} has {} URLs, the pin has {count}",
                urls.len()
            ));
        }
        sets.push((
            id,
            urls.into_iter()
                .map(|input| Entry { input, base: None })
                .collect(),
        ));
    }

    let mut tsv = String::from("id\tfile\turls\tbytes\twith_base\n");
    for (id, entries) in &sets {
        let mut text = String::new();
        for e in entries {
            text.push_str(&hex(&e.input));
            if let Some(base) = &e.base {
                text.push(' ');
                text.push_str(&hex(base));
            }
            text.push('\n');
        }
        write(&out.join(format!("{id}.hex")), text.as_bytes())?;
        let with_base = entries.iter().filter(|e| e.base.is_some()).count();
        tsv.push_str(&format!(
            "{id}\t{id}.hex\t{}\t{}\t{with_base}\n",
            entries.len(),
            bytes_of(entries)
        ));
    }
    write(&out.join("sets.tsv"), tsv.as_bytes())?;
    print!("{tsv}");
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// The bytes of C `isspace` in the C locale (ada's trim; `u8::is_ascii_whitespace` has no
/// 0x0B).
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// The lines of a URL file as ada's benchmarks read it (`split_string`): split at LF, the C
/// space bytes trimmed at both ends, empty lines dropped.
fn dataset_lines(text: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let start = line.iter().position(|&b| !is_c_space(b));
        let end = line.iter().rposition(|&b| !is_c_space(b));
        if let (Some(start), Some(end)) = (start, end)
            && let Some(kept) = line.get(start..=end)
        {
            lines.push(kept.to_vec());
        }
    }
    lines
}

/// UTF-16 units as UTF-8 (`transcode::utf16_to_utf8_lossy`, as urldiff).
fn utf8(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    utf16_to_utf8_lossy(units, &mut out);
    out
}

/// The valid cases of urltestdata.json: each object without `"failure": true`, with its base
/// when the base is a string. The comment strings of the file are skipped.
fn urltestdata_valid(text: &[u8]) -> Result<Vec<Entry>, String> {
    let json = json::parse(text).map_err(|e| format!("urltestdata.json: {e}"))?;
    let cases = json
        .as_array()
        .ok_or("urltestdata.json: the top value is not an array")?;
    let mut out = Vec::new();
    for case in cases {
        if !matches!(case, Json::Object(_))
            || case.get("failure").and_then(Json::as_bool) == Some(true)
        {
            continue;
        }
        let input = case
            .get("input")
            .and_then(Json::as_units)
            .ok_or("urltestdata.json: a case has no input string")?;
        let base = case.get("base").and_then(Json::as_units).map(utf8);
        out.push(Entry {
            input: utf8(input),
            base,
        });
    }
    Ok(out)
}

/// The strings of the C++ array `<name>[] = { ... }` in `src`: a literal is `"..."` with the
/// escapes \\ \" \' \n \t \r; adjacent literals join into one string; a comma ends an entry;
/// `//` and `/* */` comments and white space are skipped; anything else stops the read.
fn cpp_list(src: &[u8], name: &str) -> Result<Vec<Vec<u8>>, String> {
    let head = format!("{name}[] = {{");
    let mut at = src
        .windows(head.len())
        .position(|w| w == head.as_bytes())
        .ok_or_else(|| format!("no list {name}"))?
        + head.len();
    let mut out = Vec::new();
    let mut entry: Option<Vec<u8>> = None;
    loop {
        let rest = src.get(at..).unwrap_or_default();
        match rest {
            [] => return Err(format!("the list {name} has no end")),
            [b'}', ..] => {
                out.extend(entry.take());
                return Ok(out);
            }
            [b',', ..] => {
                out.push(
                    entry
                        .take()
                        .ok_or_else(|| format!("an empty entry in the list {name}"))?,
                );
                at += 1;
            }
            [b'"', ..] => {
                let (text, next) = cpp_literal(src, at + 1)?;
                entry.get_or_insert_with(Vec::new).extend(text);
                at = next;
            }
            [b'/', b'/', ..] => {
                at += rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            }
            [b'/', b'*', ..] => {
                let end = rest
                    .windows(2)
                    .position(|w| w == b"*/")
                    .ok_or_else(|| format!("a comment with no end in the list {name}"))?;
                at += end + 2;
            }
            [b, ..] if b.is_ascii_whitespace() => at += 1,
            [b, ..] => return Err(format!("byte {b:#04x} in the list {name}")),
        }
    }
}

/// The text of a C++ literal whose first byte is at `at` (after the quote), and the offset
/// after its closing quote.
fn cpp_literal(src: &[u8], mut at: usize) -> Result<(Vec<u8>, usize), String> {
    let mut text = Vec::new();
    loop {
        match src.get(at..).unwrap_or_default() {
            [] | [b'\n', ..] => return Err("a literal with no end".to_string()),
            [b'"', ..] => return Ok((text, at + 1)),
            [b'\\', e, ..] => {
                text.push(match e {
                    b'\\' | b'"' | b'\'' => *e,
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    _ => return Err(format!("the escape \\{} in a literal", char::from(*e))),
                });
                at += 2;
            }
            [b, ..] => {
                text.push(*b);
                at += 1;
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    s
}

fn bytes_of(entries: &[Entry]) -> usize {
    entries
        .iter()
        .map(|e| e.input.len() + e.base.as_ref().map_or(0, Vec::len))
        .sum()
}

// ---- urlbench run ----

/// `urlbench run <passes> <warmup>`: the timed loop (module docs).
fn run(args: &[String]) -> Result<(), String> {
    let [passes, warmup] = args else {
        return Err(USAGE.to_string());
    };
    let passes: u64 = passes.parse().map_err(|_| USAGE.to_string())?;
    let warmup: u64 = warmup.parse().map_err(|_| USAGE.to_string())?;
    if passes == 0 {
        return Err("passes must be at least 1".to_string());
    }
    let entries = read_set()?;
    eprintln!("{}", ep9_url::simd::report());

    let check = pass(&entries);
    for _ in 0..warmup {
        same(pass(&entries), check)?;
    }
    // Allocated before the timer, as ada_ref.c allocates its sums before now_ns().
    let mut sums = Vec::with_capacity(usize::try_from(passes).unwrap_or(0));
    let start = Instant::now();
    for _ in 0..passes {
        sums.push(pass(&entries));
    }
    let ns = start.elapsed().as_nanos();
    for got in sums {
        same(got, check)?;
    }
    println!(
        "URLBENCH impl=ep9_url urls={} bytes={} passes={passes} warmup={warmup} ok={} hrefbytes={} ns={ns}",
        entries.len(),
        bytes_of(&entries),
        check.0,
        check.1
    );
    Ok(())
}

/// Reads the hex lines of a set from stdin.
fn read_set() -> Result<Vec<Entry>, String> {
    let mut text = Vec::new();
    io::stdin()
        .lock()
        .read_to_end(&mut text)
        .map_err(|e| format!("stdin: {e}"))?;
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.map_err(|e| format!("line {}: {e}", index + 1))?;
        let bad = || format!("line {} is not a set line", index + 1);
        let mut words = line.split(' ');
        let input = words.next().and_then(unhex).ok_or_else(bad)?;
        let base = match words.next() {
            None => None,
            Some(word) => Some(unhex(word).ok_or_else(bad)?),
        };
        if words.next().is_some() {
            return Err(bad());
        }
        entries.push(Entry { input, base });
    }
    if entries.is_empty() {
        return Err("the set is empty".to_string());
    }
    Ok(entries)
}

fn unhex(word: &str) -> Option<Vec<u8>> {
    if !word.len().is_multiple_of(2) {
        return None;
    }
    let digits = word.as_bytes();
    (0..digits.len())
        .step_by(2)
        .map(|i| {
            let pair = std::str::from_utf8(digits.get(i..i + 2)?).ok()?;
            u8::from_str_radix(pair, 16).ok()
        })
        .collect()
}

/// One entry: `Some(href length)` when it parses (module docs). The result, a failure too, is
/// put in one `Box` under `black_box` and freed at the end: the `new ada::result` and
/// `ada_free` of ada's C API. Harness work is close, not equal: the C side makes 2 more API
/// calls per entry (`ada_is_valid`, `ada_get_href`); this side reads the `Result` once.
fn parse_entry(e: &Entry) -> Option<usize> {
    let url = match &e.base {
        None => ep9_url::parse(black_box(&e.input), None),
        Some(base) => ep9_url::parse(black_box(base), None)
            .and_then(|base| ep9_url::parse(black_box(&e.input), Some(&base))),
    };
    let url = black_box(Box::new(url));
    url.as_ref().as_ref().ok().map(|url| url.as_bytes().len())
}

/// One pass over the set: the entries that parse and the bytes of their hrefs.
fn pass(entries: &[Entry]) -> (u64, u64) {
    let (mut ok, mut bytes) = (0u64, 0u64);
    for e in entries {
        if let Some(n) = parse_entry(e) {
            ok += 1;
            bytes += n as u64;
        }
    }
    black_box((ok, bytes))
}

fn same(got: (u64, u64), check: (u64, u64)) -> Result<(), String> {
    if got == check {
        Ok(())
    } else {
        Err(format!(
            "a pass gave ok={} hrefbytes={}, the check pass ok={} hrefbytes={}",
            got.0, got.1, check.0, check.1
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_lines_trim_as_ada() {
        let text = b" a \r\n\x0b\x0c\n\tb\n\nc";
        assert_eq!(
            dataset_lines(text),
            vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]
        );
    }

    #[test]
    fn cpp_list_joins_literals_and_skips_comments() {
        let src =
            b"x\nstd::string l[] = {\n  \"a\"\n  \"b\\\"\",  // one\n  /* two */ \"c\",\n};\n";
        assert_eq!(
            cpp_list(src, "l").unwrap(),
            vec![b"ab\"".to_vec(), b"c".to_vec()]
        );
        assert_eq!(
            cpp_list(b"l[] = {\"a\"};", "l").unwrap(),
            vec![b"a".to_vec()]
        );
        assert!(cpp_list(b"l[] = {\"a\",, \"b\"};", "l").is_err());
        assert!(cpp_list(b"l[] = {\"a\" x};", "l").is_err());
        assert!(cpp_list(b"l[] = {\"a\\q\"};", "l").is_err());
        assert!(cpp_list(b"l[] = {\"a\"", "l").is_err());
        assert!(cpp_list(b"m[] = {};", "l").is_err());
    }

    #[test]
    fn urltestdata_keeps_the_valid_cases_with_their_base() {
        let text = br#"["a comment", {"input": "http://a/", "base": null, "href": "http://a/"},
            {"input": "b", "base": "http://x/", "href": "http://x/b"},
            {"input": "\uD800", "base": null, "failure": true}]"#;
        let cases = urltestdata_valid(text).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].input, b"http://a/");
        assert!(cases[0].base.is_none());
        assert_eq!(cases[1].base.as_deref(), Some(&b"http://x/"[..]));
    }

    #[test]
    fn hex_round_trip_and_a_pass() {
        assert_eq!(unhex(&hex(b"\x00\xffhttp")).unwrap(), b"\x00\xffhttp");
        assert!(unhex("abc").is_none());
        assert!(unhex("zz").is_none());
        let entries = [
            Entry {
                input: b"https://example.com/a".to_vec(),
                base: None,
            },
            Entry {
                input: b"b".to_vec(),
                base: Some(b"https://example.com/a".to_vec()),
            },
            Entry {
                input: b"b".to_vec(),
                base: Some(b"not a url".to_vec()),
            },
            Entry {
                input: b"no scheme".to_vec(),
                base: None,
            },
        ];
        // https://example.com/a (21) and https://example.com/b (21).
        assert_eq!(pass(&entries), (2, 42));
        assert_eq!(bytes_of(&entries), 21 + 1 + 21 + 1 + 9 + 9);
    }
}
