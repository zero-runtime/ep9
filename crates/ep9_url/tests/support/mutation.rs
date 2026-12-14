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
//!  a failure one line: the seed, the index, the limit and the name of the check (a panic:
//!            "no panic" and its source place); no byte of the case
//! ```
//!
//! **No case bytes in the log.** The repo is public, and CI runs this test: a failing case
//! stays off the job log, as a fuzz crash input does (`fuzz/README.md`, "No input bytes leave
//! the run"). A panic in a case is caught, and the panic hook prints nothing for it on this
//! thread (its message can hold the case, as the `to_diagram` of a `debug_assert!` does). The
//! seed and the index find the case again. A local run with `EP9_URL_SHOW_CASES=1` adds the
//! input, the base and the details to each line, and lets the panic message print; CI never
//! sets it.
//!
//! **The setter chains (phase U3).** The module `setter_chains` runs the checks of the fuzz
//! target `url_setters` on 100,000 chains of setter calls made with another fixed seed, under
//! the same log rule.

use std::cell::{Cell, RefCell};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

use super::{URLTESTDATA_FILES, urltestdata_cases, wpt_dir};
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

/// A deterministic generator (plain xorshift64, the form of the parser's unit tests). The
/// fast = general test (`fast_paths.rs`) uses it too, with its own seed.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `0..n` (`n > 0`).
    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One mutated input (module docs).
pub(super) fn mutate(rng: &mut Rng, corpus: &[Vec<u8>]) -> Vec<u8> {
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

/// A check that failed: its name, which the log line shows, and the details, which can hold
/// bytes of the case and show only with `EP9_URL_SHOW_CASES=1` (module docs).
#[derive(Debug)]
pub(super) struct Failure {
    /// The check (no byte of the case).
    pub(super) check: String,
    /// What the check saw (bytes of the case).
    pub(super) detail: String,
}

impl Failure {
    pub(super) fn new(check: &str, detail: String) -> Failure {
        Failure {
            check: check.to_string(),
            detail,
        }
    }
}

/// The checks of one input (module docs); `Ok(true)` when it parsed.
fn check(input: &[u8], base: Option<&[u8]>, options: &Options) -> Result<bool, Failure> {
    let base_url = match base {
        None => None,
        Some(text) => match parse_with(text, None, options) {
            Ok(url) => Some(url),
            Err(_) => {
                if can_parse_with(input, base, options) {
                    return Err(Failure::new(
                        "can_parse is false when the base fails",
                        String::new(),
                    ));
                }
                return Ok(false);
            }
        },
    };
    let got = parse_with(input, base_url.as_ref(), options);
    let can = can_parse_with(input, base, options);
    if can != got.is_ok() {
        return Err(Failure::new(
            "can_parse equals parse",
            format!("can_parse is {can}, parse is {}", got.is_ok()),
        ));
    }
    let Ok(url) = got else {
        return Ok(false);
    };
    if !url.as_bytes().is_ascii() {
        return Err(Failure::new(
            "the href is ASCII (I-1)",
            format!("{:?}", url.as_bytes().escape_ascii()),
        ));
    }
    if !url.validate() {
        return Err(Failure::new("validate() (I-2)", url.to_diagram()));
    }
    if url.as_bytes().len() as u64 > u64::from(options.max_input_length) {
        return Err(Failure::new(
            "the href fits the limit",
            format!("{:?}", url.href()),
        ));
    }
    if url.max_input_length() != options.max_input_length {
        return Err(Failure::new("the Url keeps the limit", String::new()));
    }
    let rebuilt = rebuild(&url);
    if rebuilt != url.href() {
        return Err(Failure::new(
            "the getters rebuild the href",
            format!("{rebuilt:?}, not {:?}", url.href()),
        ));
    }
    match parse_with(url.as_bytes(), None, options) {
        Ok(again) if again.href() == url.href() => Ok(true),
        Ok(again) => Err(Failure::new(
            "the href parses again to itself",
            format!("{:?} parses again to {:?}", url.href(), again.href()),
        )),
        Err(_) => Err(Failure::new(
            "the href parses again to itself",
            format!("{:?} does not parse again", url.href()),
        )),
    }
}

thread_local! {
    /// Whether the panic hook stays quiet for a panic on this thread (module docs).
    static QUIET: Cell<bool> = const { Cell::new(false) };
    /// The source place of the last quiet panic on this thread.
    static QUIET_PLACE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs the checks of one case; a panic becomes the failure "no panic" with its source place.
/// With `quiet`, the panic hook prints nothing for a panic on this thread (its message can
/// hold the case); a panic on any other thread goes to the hook that was there before.
pub(super) fn run_checks<T>(
    quiet: bool,
    checks: impl FnOnce() -> Result<T, Failure>,
) -> Result<T, Failure> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if QUIET.with(Cell::get) {
                let place = info.location().map(ToString::to_string);
                QUIET_PLACE.with(|p| *p.borrow_mut() = place);
            } else {
                before(info);
            }
        }));
    });
    QUIET.with(|q| q.set(quiet));
    let result = panic::catch_unwind(AssertUnwindSafe(checks));
    QUIET.with(|q| q.set(false));
    result.unwrap_or_else(|_| {
        let place = QUIET_PLACE.with(|p| p.borrow_mut().take());
        Err(Failure::new(
            &format!(
                "no panic (at {})",
                place.as_deref().unwrap_or("the place above")
            ),
            String::new(),
        ))
    })
}

/// The log line of a failed case (module docs): the seed, the index, the limit and the check;
/// with `shown` (`EP9_URL_SHOW_CASES=1`) also the input, the base and the details.
fn failure_line(
    i: usize,
    limit: u32,
    failure: &Failure,
    shown: Option<(&[u8], Option<&[u8]>)>,
) -> String {
    let mut line = format!("seed {SEED:#x} #{i} limit {limit}: {}", failure.check);
    if let Some((input, base)) = shown {
        line.push_str(&format!(
            "\n  input {:?} base {:?}\n  {}",
            input.escape_ascii().to_string(),
            base.map(|b| b.escape_ascii().to_string()),
            failure.detail
        ));
    }
    line
}

/// A failed case shows as the seed, the index, the limit and the check, with no byte of the
/// case, also for a panic whose message holds them; `EP9_URL_SHOW_CASES=1` adds them.
#[test]
fn failure_lines_hold_no_case_bytes() {
    let input = b"http://192.0.2.7/case-bytes";
    let base = Some(&b"http://example.com/base-bytes"[..]);
    let panicked =
        run_checks::<bool>(true, || panic!("{}", String::from_utf8_lossy(input))).unwrap_err();
    assert!(panicked.check.starts_with("no panic (at "), "{panicked:?}");
    assert!(panicked.check.contains("mutation.rs:"), "{panicked:?}");
    let failed = Failure::new(
        "validate() (I-2)",
        "http://192.0.2.7/case-bytes".to_string(),
    );
    for failure in [&panicked, &failed] {
        let line = failure_line(7, 99, failure, None);
        assert!(
            line.starts_with(&format!("seed {SEED:#x} #7 limit 99: {}", failure.check)),
            "{line}"
        );
        assert!(!line.contains("bytes"), "{line}");
        let shown = failure_line(7, 99, failure, Some((input, base)));
        assert!(
            shown.contains("case-bytes") && shown.contains("base-bytes"),
            "{shown}"
        );
    }
    // A check that passes gives its value back.
    assert!(matches!(run_checks(true, || Ok(true)), Ok(true)));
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

    let show = std::env::var("EP9_URL_SHOW_CASES").is_ok_and(|v| v == "1");
    let mut rng = Rng(SEED);
    let (mut parsed, mut limited) = (0usize, 0usize);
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
        match run_checks(!show, || check(&input, base, &options)) {
            Ok(true) => parsed += 1,
            Ok(false) => {}
            Err(failure) => failures.push(failure_line(
                i,
                options.max_input_length,
                &failure,
                show.then_some((input.as_slice(), base)),
            )),
        }
        if failures.len() >= 20 {
            break;
        }
    }
    println!(
        "seeded_mutations: {INPUTS} inputs from {} corpus texts and {} bases: {parsed} parse, \
         {limited} with a limit, {} fail",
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

/// The seeded setter chains (R38 sections 4.3 and 9.5, phase U3): the checks of the fuzz target
/// `url_setters` (`fuzz/fuzz_targets/url_setters.rs`) on chains made with a fixed seed, so a
/// false report of that target shows here first. Its log lines hold no byte of a case (the
/// rule of the module docs); `EP9_URL_SHOW_CASES=1` adds them.
///
/// ```text
///  starts    the hrefs of the urltestdata successes and of the setter files (at most MAX_LEN
///            bytes), parsed
///  values    the urltestdata inputs, the new values of the setter files and the PIECES
///  chain i   a start; every 4th chain parsed again with a limit just above its href; then 1
///            to 8 steps: an op of OPS (the op byte of url_setters) with a value, or a value
///            after the mutator
///  checks    those of url_setters: a setter that gives false leaves the URL equal to its
///            clone (rule P-2); set_href equals can_parse_with (the URL's limit), and when it
///            gives true the URL equals parse_with of the value; a clear method clears its
///            part; on a file URL a host setter that gives true leaves no host "localhost" and
///            set_pathname no first drive letter with "|"; after each step the href is ASCII
///            (I-1), validate() (I-2), the href fits the limit, the URL keeps its limit, the
///            getters rebuild the href, and the href parses again (the same limit) to the same
///            URL (rule P-2; not the host type, and a file URL that the protocol setter made
///            parses again to its href with the host "localhost" made empty and a first drive
///            letter "C|" written "C:": see `file_reparse_href`); origin() is "null" or parses
///            to the same origin; an href_from_file result is ASCII, fits the limit and parses
///            to itself
///  a failure one line: the seed, the chain, the step and the op, and the name of the check
/// ```
mod setter_chains {
    use super::super::json::Json;
    use super::super::{read_json, utf8};
    use super::{
        Failure, MAX_LEN, PIECES, Rng, URLTESTDATA_FILES, mutate, rebuild, run_checks,
        urltestdata_cases, wpt_dir,
    };
    use crate::{Options, Url, can_parse_with, href_from_file_with, parse, parse_with};

    /// The number of chains.
    const CHAINS: usize = 100_000;

    /// The seed of the chains.
    const CHAIN_SEED: u64 = 0x5EED_0038_0003_5E77;

    /// The steps by number: the op byte of the fuzz target `url_setters` (mod 15).
    const OPS: [&str; 15] = [
        "set_href",
        "set_protocol",
        "set_username",
        "set_password",
        "set_host",
        "set_hostname",
        "set_port",
        "set_pathname",
        "set_search",
        "set_hash",
        "clear_port",
        "clear_search",
        "clear_hash",
        "href_from_file",
        "origin",
    ];

    /// The rules every URL keeps after a step (the docs of the module).
    fn rules(url: &Url, options: &Options) -> Result<(), Failure> {
        let href = url.as_bytes();
        if !href.is_ascii() {
            return Err(Failure::new(
                "the href is ASCII (I-1)",
                format!("{:?}", href.escape_ascii().to_string()),
            ));
        }
        if !url.validate() {
            return Err(Failure::new("validate() (I-2)", url.to_diagram()));
        }
        if href.len() as u64 > u64::from(options.max_input_length) {
            return Err(Failure::new(
                "the href fits the limit",
                format!("{:?}", url.href()),
            ));
        }
        if url.max_input_length() != options.max_input_length {
            return Err(Failure::new("the URL keeps its limit", String::new()));
        }
        let rebuilt = rebuild(url);
        if rebuilt != url.href() {
            return Err(Failure::new(
                "the getters rebuild the href",
                format!("{rebuilt:?}, not {:?}", url.href()),
            ));
        }
        let Ok(mut again) = parse_with(href, None, options) else {
            return Err(Failure::new(
                "the href parses again to the same URL (P-2)",
                format!("{:?} does not parse again", url.href()),
            ));
        };
        // A file URL that the protocol setter made (R38 section 9.5, the triage of the 2 checks:
        // the same result in ada keeps the port and weakens the check for that class).
        if let Some(expected) = file_reparse_href(url) {
            if again.href() == expected {
                return Ok(());
            }
        } else {
            // The host type is not compared: a domain or an opaque host leaves ada's host type
            // as it was (host.rs, "The host type"; ada reads it nowhere), and a parse starts
            // from DEFAULT.
            again.host_type = url.host_type;
            if again == *url {
                return Ok(());
            }
        }
        Err(Failure::new(
            "the href parses again to the same URL (P-2)",
            format!(
                "{}\nparses again to\n{}",
                url.to_diagram(),
                again.to_diagram()
            ),
        ))
    }

    /// Whether the first segment of a pathname is a Windows drive letter with "|": a letter and
    /// "|", then the end or "/". A parse of a file URL writes it with ":" (ada
    /// url_aggregator.cpp:1704-1714, the path state of the URL Standard).
    fn bar_drive_letter(pathname: &str) -> bool {
        matches!(pathname.as_bytes(), [b'/', letter, b'|', rest @ ..]
            if letter.is_ascii_alphabetic() && matches!(rest.first(), None | Some(b'/')))
    }

    /// The href that a parse gives for a file URL with the host "localhost" or a first drive
    /// letter with "|", or None for any other URL. Only the protocol setter makes such a URL:
    /// it changes the scheme and keeps the host and the path (the scheme state with a state
    /// override of the URL Standard; ada parse_scheme_with_colon, url_aggregator.cpp:44-125),
    /// so `http://localhost/C|/a` becomes `file://localhost/C|/a`. A parse makes the host
    /// "localhost" empty and writes the drive letter with ":": `file:///C:/a`. A file URL has
    /// no credentials and no port, so its href is `file://`, the host, the pathname, then the
    /// query and the fragment (None when it is not: the full check then reports the URL).
    fn file_reparse_href(url: &Url) -> Option<String> {
        let (localhost, path) = (url.hostname() == "localhost", url.pathname());
        let drive = bar_drive_letter(path);
        if url.protocol() != "file:" || !(localhost || drive) {
            return None;
        }
        let rest = url
            .href()
            .strip_prefix("file://")?
            .strip_prefix(url.host())?
            .strip_prefix(path)?;
        let mut out = String::from("file://");
        if !localhost {
            out.push_str(url.host());
        }
        match (drive, path.get(..2), path.get(3..)) {
            (true, Some(head), Some(tail)) => {
                out.push_str(head);
                out.push(':');
                out.push_str(tail);
            }
            _ => out.push_str(path),
        }
        out.push_str(rest);
        Some(out)
    }

    /// One step: the op `op` (OPS) with `value`, then its checks. `Ok(true)` when a setter gave
    /// false.
    fn step(url: &mut Url, op: usize, value: &[u8], options: &Options) -> Result<bool, Failure> {
        let before = url.clone();
        let returned = match op {
            0 => {
                let parsed = url.set_href(value);
                if parsed != can_parse_with(value, None, options) {
                    return Err(Failure::new(
                        "set_href equals can_parse",
                        format!("set_href gives {parsed}"),
                    ));
                }
                // ada :541: on success the URL is the parse of the value (the same limit).
                if parsed && !parse_with(value, None, options).is_ok_and(|direct| *url == direct) {
                    return Err(Failure::new(
                        "a set_href that gives true equals a parse of the value",
                        format!("{:?} -> {:?}", before.href(), url.href()),
                    ));
                }
                Some(parsed)
            }
            1 => Some(url.set_protocol(value)),
            2 => Some(url.set_username(value)),
            3 => Some(url.set_password(value)),
            4 => Some(url.set_host(value)),
            5 => Some(url.set_hostname(value)),
            6 => Some(url.set_port(value)),
            7 => Some(url.set_pathname(value)),
            8 => {
                url.set_search(value);
                None
            }
            9 => {
                url.set_hash(value);
                None
            }
            10 => {
                url.clear_port();
                if url.has_port() || !url.port().is_empty() {
                    return Err(Failure::new("clear_port clears the port", url.to_diagram()));
                }
                None
            }
            11 => {
                url.clear_search();
                if url.has_search() || !url.search().is_empty() {
                    return Err(Failure::new(
                        "clear_search clears the query",
                        url.to_diagram(),
                    ));
                }
                None
            }
            12 => {
                url.clear_hash();
                if url.has_hash() || !url.hash().is_empty() {
                    return Err(Failure::new(
                        "clear_hash clears the fragment",
                        url.to_diagram(),
                    ));
                }
                None
            }
            13 => return from_file(value, options).map(|()| false),
            _ => return origin(url).map(|()| false),
        };
        if returned == Some(false) && *url != before {
            return Err(Failure::new(
                "a setter that gives false leaves the URL as it was (P-2)",
                format!("{:?} -> {:?}", before.href(), url.href()),
            ));
        }
        // The 2 forms that file_reparse_href lets a parse change come only from the protocol
        // setter: the host setters make "localhost" empty (ada :865-869) and set_pathname
        // writes a first drive letter with ":" (ada :1704-1714).
        if returned == Some(true) && url.protocol() == "file:" {
            if matches!(op, 4 | 5) && url.hostname() == "localhost" {
                return Err(Failure::new(
                    "a host setter on a file URL leaves no host localhost",
                    format!("{:?} -> {:?}", before.href(), url.href()),
                ));
            }
            if op == 7 && bar_drive_letter(url.pathname()) {
                return Err(Failure::new(
                    "set_pathname on a file URL leaves no drive letter with |",
                    format!("{:?} -> {:?}", before.href(), url.href()),
                ));
            }
        }
        rules(url, options)?;
        Ok(returned == Some(false))
    }

    /// The origin check (the docs of the module).
    fn origin(url: &Url) -> Result<(), Failure> {
        let origin = url.origin();
        if !origin.is_ascii() {
            return Err(Failure::new("the origin is ASCII", origin));
        }
        if origin == "null" {
            return Ok(());
        }
        match parse(origin.as_bytes(), None) {
            Ok(again) if again.origin() == origin => Ok(()),
            Ok(again) => Err(Failure::new(
                "the origin parses to the same origin",
                format!("{origin:?} -> {:?}", again.origin()),
            )),
            Err(_) => Err(Failure::new("the origin parses", origin)),
        }
    }

    /// The href_from_file check (the docs of the module).
    fn from_file(value: &[u8], options: &Options) -> Result<(), Failure> {
        let Some(href) = href_from_file_with(value, options) else {
            return Ok(());
        };
        let shown = || format!("{:?}", href.escape_ascii().to_string());
        if !href.is_ascii() {
            return Err(Failure::new("the file href is ASCII", shown()));
        }
        if href.len() as u64 > u64::from(options.max_input_length) {
            return Err(Failure::new("the file href fits the limit", shown()));
        }
        match parse_with(&href, None, options) {
            Ok(url) if url.as_bytes() == href.as_slice() => Ok(()),
            Ok(url) => Err(Failure::new(
                "the file href parses again to itself",
                format!("{} -> {:?}", shown(), url.href()),
            )),
            Err(_) => Err(Failure::new(
                "the file href parses again to itself",
                shown(),
            )),
        }
    }

    /// The hrefs and the new values of the setter files of `dir`.
    fn setter_texts(dir: &std::path::Path, starts: &mut Vec<Vec<u8>>, values: &mut Vec<Vec<u8>>) {
        for file in ["setters_tests.json", "ada_extra_setters_tests.json"] {
            let Json::Object(categories) = read_json(dir, file) else {
                panic!("{file}: not an object");
            };
            for (_, items) in &categories {
                // The comment member is an array of strings: it adds nothing.
                for item in items.as_array().unwrap_or_default() {
                    if let Some(href) = item.get("href").and_then(Json::as_units) {
                        starts.push(utf8(href));
                    }
                    if let Some(value) = item.get("new_value").and_then(Json::as_units) {
                        values.push(utf8(value));
                    }
                }
            }
        }
    }

    /// The protocol setter into `file` keeps the host and the path, as ada does; the checks
    /// take the 2 forms that a parse changes (`file_reparse_href`), and the host setters and
    /// set_pathname then give the forms a parse gives. Each step of each chain passes every
    /// check; the hrefs are pinned.
    #[test]
    fn protocol_change_to_file() {
        /// The steps of a chain: (the op of OPS, the value).
        type Steps = &'static [(usize, &'static str)];
        let options = Options::default();
        // (start, steps, the href after the last step)
        let chains: [(&str, Steps, &str); 6] = [
            ("http://x/C|/a", &[(1, "file")], "file://x/C|/a"),
            ("ws://x/c|", &[(1, "file")], "file://x/c|"),
            ("https://localhost/", &[(1, "file")], "file://localhost/"),
            (
                "http://localhost/C|/a?q#f",
                &[(1, "file"), (8, "r")],
                "file://localhost/C|/a?r#f",
            ),
            (
                "http://x/C|/a",
                &[(1, "file"), (5, "LOCALHOST"), (7, "/C|/b")],
                "file:///C:/b",
            ),
            (
                "http://localhost/C|/a",
                &[(1, "file"), (4, "h"), (1, "http")],
                "http://h/C|/a",
            ),
        ];
        for (start, steps, end) in chains {
            let mut url = parse(start.as_bytes(), None).unwrap();
            for &(op, value) in steps {
                match step(&mut url, op, value.as_bytes(), &options) {
                    Ok(refused) => assert!(!refused, "{start}: {} {value} gave false", OPS[op]),
                    Err(failure) => {
                        panic!(
                            "{start}: {} {value}: {}\n{}",
                            OPS[op], failure.check, failure.detail
                        )
                    }
                }
            }
            assert_eq!(url.href(), end, "{start}");
        }
    }

    #[test]
    fn seeded_setter_chains() {
        let Some(dir) = wpt_dir("seeded_setter_chains") else {
            return;
        };
        let (mut starts, mut values) = (Vec::new(), Vec::new());
        for (file, _) in URLTESTDATA_FILES {
            for case in urltestdata_cases(&dir, file) {
                if let Some(expected) = case.expected {
                    starts.push(expected.href);
                }
                values.push(case.input);
            }
        }
        setter_texts(&dir, &mut starts, &mut values);
        values.extend(PIECES.iter().map(|piece| piece.to_vec()));
        starts.retain(|s| s.len() <= MAX_LEN);
        values.retain(|v| v.len() <= MAX_LEN);
        starts.sort();
        starts.dedup();
        values.sort();
        values.dedup();
        let starts: Vec<Url> = starts.iter().filter_map(|s| parse(s, None).ok()).collect();
        assert!(
            starts.len() > 500 && values.len() > 1_000,
            "{} {}",
            starts.len(),
            values.len()
        );

        let show = std::env::var("EP9_URL_SHOW_CASES").is_ok_and(|v| v == "1");
        let mut rng = Rng(CHAIN_SEED);
        let (mut steps, mut refused, mut limited) = (0usize, 0usize, 0usize);
        let mut failures = Vec::new();
        'chains: for i in 0..CHAINS {
            let start = &starts[rng.below(starts.len())];
            let (mut url, options) = if i % 4 == 3 {
                // A limit just above the href, so that a step can pass it.
                let options = Options {
                    max_input_length: (start.as_bytes().len() + rng.below(64)) as u32,
                };
                match parse_with(start.as_bytes(), None, &options) {
                    Ok(url) => (url, options),
                    Err(_) => {
                        failures.push(format!(
                            "chain seed {CHAIN_SEED:#x} #{i}: a start parses with a limit at its length"
                        ));
                        continue;
                    }
                }
            } else {
                (start.clone(), Options::default())
            };
            if options != Options::default() {
                limited += 1;
            }
            for s in 0..1 + rng.below(8) {
                let op = rng.below(OPS.len());
                let value = if rng.below(2) == 0 {
                    values[rng.below(values.len())].clone()
                } else {
                    mutate(&mut rng, &values)
                };
                let start_href = show.then(|| url.href().to_string());
                steps += 1;
                match run_checks(!show, || step(&mut url, op, &value, &options)) {
                    Ok(true) => refused += 1,
                    Ok(false) => {}
                    Err(failure) => {
                        let mut line = format!(
                            "chain seed {CHAIN_SEED:#x} #{i} step {s} {} limit {}: {}",
                            OPS[op], options.max_input_length, failure.check
                        );
                        if show {
                            line.push_str(&format!(
                                "\n  url {:?} value {:?}\n  {}",
                                start_href.unwrap_or_default(),
                                value.escape_ascii().to_string(),
                                failure.detail
                            ));
                        }
                        failures.push(line);
                        if failures.len() >= 20 {
                            break 'chains;
                        }
                        continue 'chains;
                    }
                }
            }
        }
        println!(
            "seeded_setter_chains: {CHAINS} chains from {} starts and {} values: {steps} steps, \
             {refused} setters give false, {limited} chains with a limit, {} fail",
            starts.len(),
            values.len(),
            failures.len()
        );
        assert!(
            failures.is_empty(),
            "seeded setter chain failure(s) (the first 20 at most):\n{}",
            failures.join("\n")
        );
        // The chains must keep a share of setters that change the URL and of setters that refuse.
        assert!(
            refused > steps / 20 && refused < steps / 2,
            "{refused} of {steps}"
        );
    }
}
