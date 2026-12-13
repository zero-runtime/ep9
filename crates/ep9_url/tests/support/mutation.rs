// ep9 code, not ported from ada-url (R38 section 9.5: the seeded mutation test).

//! L3: the seeded mutation test (R38 section 9.5). 200,000 inputs made from the WPT inputs by
//! a mutator with a fixed seed go through `parse`, `validate()`, the re-parse check and
//! `can_parse`. The seed, the edits and the corpus (the files of the pin) are fixed, so the
//! test runs the same inputs each time: it can fail only on a change of the crate. It is the
//! panic guard that runs in CI from U1c, before a URL fuzz target is in `FUZZ_SMOKE`; its
//! checks are the checks of the fuzz target `url_parse` (`fuzz/fuzz_targets/url_parse.rs`), so
//! a false report of that target shows here first.
//!
//! ```text
//!  corpus    the inputs and the bases of the 4 urltestdata files (through the transcoder)
//!  bases     the bases that parse
//!  input i   a corpus input, then 1 to 4 edits: set a byte, insert a URL piece, cut a range,
//!            splice with another input, copy a range, flip the case of a range (at most
//!            MAX_LEN bytes)
//!            odd i: against a random base; every 8th i: a random length limit (Options)
//!  checks    no panic; can_parse_with equals the parses succeeding (the base first); on a
//!            success: the href is ASCII (I-1), validate() (I-2), the href fits the limit,
//!            the Url keeps the limit, the getters rebuild the href, and the href parses
//!            again (same limit, no base) to the same href
//! ```

use super::{URLTESTDATA_FILES, urltestdata_cases, wpt_dir};
use crate::host::idna_step;
use crate::{Options, Url, can_parse_with, parse, parse_with};

/// The number of inputs (R38 section 9.5: 200,000).
const INPUTS: usize = 200_000;

/// The seed of the generator.
const SEED: u64 = 0x5EED_0038_0001_0C1C;

/// The longest input the mutator makes.
const MAX_LEN: usize = 2048;

/// The pieces an insert puts in: URL delimiters, dot segments, escapes (valid, bad, of a
/// non-ASCII byte), C0 controls and the 3 that the parser strips, non-ASCII and invalid UTF-8
/// bytes, IPv4 and IPv6 forms, Windows drive letters, schemes, ports, and the bytes of the
/// percent-encode sets.
const PIECES: &[&[u8]] = &[
    b"/",
    b"//",
    b"\\",
    b"?",
    b"#",
    b"@",
    b":",
    b"[",
    b"]",
    b".",
    b"..",
    b"%",
    b"%2e",
    b"%2E",
    b"%2e%2e",
    b".%2E",
    b"%25",
    b"%41",
    b"%zz",
    b"%0",
    b"%00",
    b"%c3%a9",
    b"%ff",
    b"\t",
    b"\n",
    b"\r",
    b" ",
    b"\x00",
    b"\x01",
    b"\x1f",
    b"\x7f",
    b"\xc3\xa9",
    b"\xef\xbf\xbd",
    b"\xf0\x9f\x98\x80",
    b"\xff",
    b"\x80",
    b"\xc3",
    b"xn--",
    b"XN--a",
    b"0x",
    b"0X7f",
    b"1.2.3.4",
    b"127.1",
    b"4294967296",
    b"::",
    b"::1",
    b"[::1]",
    b"::ffff:1.2.3.4",
    b"C:",
    b"c|",
    b"/C:/",
    b"http:",
    b"https:",
    b"file:",
    b"ws:",
    b"wss:",
    b"ftp:",
    b"foo:",
    b"mailto:",
    b"javascript:",
    b"localhost",
    b":0",
    b":80",
    b":443",
    b":65535",
    b":65536",
    b"user:pass@",
    b"^",
    b"|",
    b"<",
    b">",
    b"\"",
    b"`",
    b"{",
    b"}",
    b"'",
    b"=",
    b"&",
    b"+",
];

/// A deterministic generator (plain xorshift64, the form of the parser's unit tests).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `0..n` (`n > 0`).
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One mutated input (module docs).
fn mutate(rng: &mut Rng, corpus: &[Vec<u8>]) -> Vec<u8> {
    let mut s = corpus[rng.below(corpus.len())].clone();
    for _ in 0..1 + rng.below(4) {
        let len = s.len();
        match rng.below(6) {
            0 if len > 0 => {
                // Set a byte: a byte of a random piece, or any byte.
                let piece = PIECES[rng.below(PIECES.len())];
                let b = if rng.below(2) == 0 {
                    piece[rng.below(piece.len())]
                } else {
                    rng.below(256) as u8
                };
                s[rng.below(len)] = b;
            }
            1 => {
                let at = rng.below(len + 1);
                let piece = PIECES[rng.below(PIECES.len())];
                s.splice(at..at, piece.iter().copied());
            }
            2 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(8)).min(len);
                s.drain(at..end);
            }
            3 => {
                // Splice: this input up to a point, then another input from a point.
                let other = &corpus[rng.below(corpus.len())];
                s.truncate(rng.below(len + 1));
                s.extend_from_slice(&other[rng.below(other.len() + 1)..]);
            }
            4 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(16)).min(len);
                let copy = s[at..end].to_vec();
                let to = rng.below(len + 1);
                s.splice(to..to, copy);
            }
            5 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(16)).min(len);
                for b in &mut s[at..end] {
                    if b.is_ascii_alphabetic() {
                        *b ^= 0x20;
                    }
                }
            }
            _ => {}
        }
    }
    s.truncate(MAX_LEN);
    s
}

/// The href rebuilt from the getters and the `has_*` tests, by the URL serializer of the URL
/// Standard: scheme, `//` and the credentials and host when there is a host, `/.` for a path
/// that starts with `//` and has no host (not opaque), the path, the query and the fragment
/// (an empty one keeps its `?` or `#`: the getters give "" for it).
fn rebuild(url: &Url) -> String {
    let mut s = String::from(url.protocol());
    if url.has_hostname() {
        s.push_str("//");
        if url.has_credentials() {
            s.push_str(url.username());
            if url.has_password() {
                s.push(':');
                s.push_str(url.password());
            }
            s.push('@');
        }
        s.push_str(url.host());
    } else if !url.has_opaque_path() && url.pathname().starts_with("//") {
        s.push_str("/.");
    }
    s.push_str(url.pathname());
    if url.has_search() {
        s.push_str(if url.search().is_empty() {
            "?"
        } else {
            url.search()
        });
    }
    if url.has_hash() {
        s.push_str(if url.hash().is_empty() {
            "#"
        } else {
            url.hash()
        });
    }
    s
}

/// The checks of one input (module docs); `Ok(true)` when it parsed.
fn check(input: &[u8], base: Option<&[u8]>, options: &Options) -> Result<bool, String> {
    let base_url = match base {
        None => None,
        Some(text) => match parse_with(text, None, options) {
            Ok(url) => Some(url),
            Err(_) => {
                if can_parse_with(input, base, options) {
                    return Err("can_parse is true, and the base does not parse".into());
                }
                return Ok(false);
            }
        },
    };
    let got = parse_with(input, base_url.as_ref(), options);
    let can = can_parse_with(input, base, options);
    if can != got.is_ok() {
        return Err(format!("can_parse is {can}, parse is {}", got.is_ok()));
    }
    let Ok(url) = got else {
        return Ok(false);
    };
    if !url.as_bytes().is_ascii() {
        return Err(format!(
            "the href is not ASCII: {:?}",
            url.as_bytes().escape_ascii()
        ));
    }
    if !url.validate() {
        return Err(format!("validate() is false:\n{}", url.to_diagram()));
    }
    if url.as_bytes().len() as u64 > u64::from(options.max_input_length) {
        return Err(format!("the href {:?} passes the limit", url.href()));
    }
    if url.max_input_length() != options.max_input_length {
        return Err("the Url does not keep the limit".into());
    }
    let rebuilt = rebuild(&url);
    if rebuilt != url.href() {
        return Err(format!(
            "the getters rebuild {rebuilt:?}, not {:?}",
            url.href()
        ));
    }
    match parse_with(url.as_bytes(), None, options) {
        Ok(again) if again.href() == url.href() => Ok(true),
        Ok(again) => Err(format!(
            "the href {:?} parses again to {:?}",
            url.href(),
            again.href()
        )),
        Err(_) => Err(format!("the href {:?} does not parse again", url.href())),
    }
}

#[test]
fn seeded_mutations() {
    let Some(dir) = wpt_dir("seeded_mutations") else {
        return;
    };
    let mut corpus: Vec<Vec<u8>> = Vec::new();
    let mut bases: Vec<Vec<u8>> = Vec::new();
    for (file, _) in URLTESTDATA_FILES {
        for case in urltestdata_cases(&dir, file) {
            corpus.push(case.input);
            if let Some(base) = case.base {
                if !bases.contains(&base) && parse(&base, None).is_ok() {
                    bases.push(base.clone());
                }
                corpus.push(base);
            }
        }
    }
    assert!(
        corpus.len() > 1_000 && bases.len() > 20,
        "{} {}",
        corpus.len(),
        bases.len()
    );

    let mut rng = Rng(SEED);
    let (mut parsed, mut limited, mut idna) = (0usize, 0usize, 0usize);
    let mut failures = Vec::new();
    for i in 0..INPUTS {
        let input = mutate(&mut rng, &corpus);
        let base = (i % 2 == 1).then(|| bases[rng.below(bases.len())].as_slice());
        let options = if i % 8 == 7 {
            limited += 1;
            Options {
                max_input_length: rng.below(input.len() * 2 + 32) as u32,
            }
        } else {
            Options::default()
        };
        idna_step::take();
        match check(&input, base, &options) {
            Ok(true) => parsed += 1,
            Ok(false) => {}
            Err(why) => failures.push(format!(
                "#{i} {:?} base {:?} limit {}: {why}",
                input.escape_ascii().to_string(),
                base.map(|b| b.escape_ascii().to_string()),
                options.max_input_length
            )),
        }
        if idna_step::take() > 0 {
            idna += 1;
        }
        if failures.len() >= 20 {
            break;
        }
    }
    println!(
        "seeded_mutations: {INPUTS} inputs from {} corpus texts and {} bases: {parsed} parse, \
         {limited} with a limit, {idna} reach the IDNA step (U2), {} fail",
        corpus.len(),
        bases.len(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "seeded mutation failure(s) (the first 20 at most):\n{}",
        failures.join("\n")
    );
    // The mutator must keep a share of the inputs valid, or the checks test little.
    assert!(parsed > INPUTS / 4, "{parsed}");
}
