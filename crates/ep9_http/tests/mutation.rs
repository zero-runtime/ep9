// ep9 code (R40 W4-3, plan section 6.4).

//! The checks of the fuzz target `http_feed` (`tests/support/audit.rs`) on seeded inputs, so
//! they also run in plain `cargo test`: each case is a vector input with 1 to 4 random edits,
//! fed whole and in random cuts.
//!
//! ```text
//! the inputs of the 13 vector files (each cut to its first 4,096 bytes, the fuzz max_len)
//!   -> 1 to 4 edits: flip a byte | insert a dict token | delete a range | copy a range
//!                    | CR LF <-> LF | splice 2 inputs
//!      (half the cases start from an input that has a head; half the inserts go to a line
//!      start)
//!   -> 0 to 8 cut points; every 8th case the tiny limits, every 5th case no Host rule
//!   -> audit::check (checks 1 to 6)
//! 200,000 cases with --release, 20,000 in debug; a fixed seed (printed); 300 s time guard
//! ```
//!
//! A control test shows that the audit can fail: its plain reading refuses each vector input
//! whose wants end in `reject`, and no other.

mod support;

use std::time::{Duration, Instant};

use ep9_http::{Conn, Limits};
use support::audit::{self, End, Input, TINY};
use support::rng::{Rng, seed_of};
use support::vecfile::{Case, Item, escape, read};

/// The longest input (the `-max_len` of `fuzz/scripts/run.sh`).
const MAX_LEN: usize = 4096;

/// The tokens of the "insert" edit (the words of `fuzz/dict/http.dict`).
const DICT: &[&[u8]] = &[
    b"\r\n",
    b"\r\n\r\n",
    b"\n",
    b"\r",
    b" ",
    b"\t",
    b":",
    b";",
    b"=",
    b"\"",
    b",",
    b"\0",
    b"\x7f",
    b"\x80",
    b"GET ",
    b"POST ",
    b"CONNECT ",
    b" HTTP/1.1",
    b" HTTP/1.0",
    b" HTTP/2.0",
    b"Host: a\r\n",
    b"Content-Length: ",
    b"Content-Length: 5\r\n",
    b"Transfer-Encoding: chunked\r\n",
    b"chunked",
    b"Connection: close\r\n",
    b"keep-alive",
    b"Expect: 100-continue\r\n",
    b"0\r\n\r\n",
    b"5\r\nhello\r\n",
    b"ffffffffffffffff",
    b"GET / HTTP/1.1\r\nHost: a\r\n\r\n",
];

/// The 13 vector files: (name, text, ported).
const FILES: [(&str, &str, bool); 13] = [
    (
        "node-parser.vec",
        include_str!("data/node-parser.vec"),
        true,
    ),
    (
        "node-reject.vec",
        include_str!("data/node-reject.vec"),
        true,
    ),
    ("ep9-extra.vec", include_str!("data/ep9-extra.vec"), false),
    (
        "llhttp-connection.vec",
        include_str!("data/llhttp-connection.vec"),
        true,
    ),
    (
        "llhttp-content-length.vec",
        include_str!("data/llhttp-content-length.vec"),
        true,
    ),
    (
        "llhttp-invalid.vec",
        include_str!("data/llhttp-invalid.vec"),
        true,
    ),
    (
        "llhttp-lenient-header-value-relaxed.vec",
        include_str!("data/llhttp-lenient-header-value-relaxed.vec"),
        true,
    ),
    (
        "llhttp-lenient-headers.vec",
        include_str!("data/llhttp-lenient-headers.vec"),
        true,
    ),
    (
        "llhttp-method.vec",
        include_str!("data/llhttp-method.vec"),
        true,
    ),
    (
        "llhttp-pipelining.vec",
        include_str!("data/llhttp-pipelining.vec"),
        true,
    ),
    (
        "llhttp-sample.vec",
        include_str!("data/llhttp-sample.vec"),
        true,
    ),
    (
        "llhttp-transfer-encoding.vec",
        include_str!("data/llhttp-transfer-encoding.vec"),
        true,
    ),
    ("llhttp-uri.vec", include_str!("data/llhttp-uri.vec"), true),
];

/// Every case of the 13 vector files, with its file name.
fn all_cases() -> Vec<(&'static str, Case)> {
    let mut out = Vec::new();
    for (name, text, ported) in FILES {
        let cases = read(text, ported).unwrap_or_else(|e| panic!("{name} does not read: {e}"));
        out.extend(cases.into_iter().map(|c| (name, c)));
    }
    out
}

fn seeds() -> Vec<Vec<u8>> {
    all_cases()
        .into_iter()
        .map(|(_, c)| {
            let mut input = c.input;
            input.truncate(MAX_LEN);
            input
        })
        .collect()
}

fn range(rng: &mut Rng, len: usize) -> (usize, usize) {
    let a = rng.below(len + 1);
    let b = a + rng.below(len - a + 1).min(64);
    (a, b)
}

/// One random edit of `data` (`other` is the second input of a splice).
fn edit(rng: &mut Rng, data: &mut Vec<u8>, other: &[u8]) {
    match rng.below(6) {
        0 if !data.is_empty() => {
            let i = rng.below(data.len());
            if rng.below(2) == 0 {
                data[i] ^= 1 << rng.below(8);
            } else {
                data[i] = rng.below(256) as u8;
            }
        }
        1 => {
            let tok = DICT[rng.below(DICT.len())];
            let starts: Vec<usize> = data
                .iter()
                .enumerate()
                .filter(|&(_, &b)| b == b'\n')
                .map(|(i, _)| i + 1)
                .collect();
            let at = if !starts.is_empty() && rng.below(2) == 0 {
                starts[rng.below(starts.len())]
            } else {
                rng.below(data.len() + 1)
            };
            data.splice(at..at, tok.iter().copied());
        }
        2 => {
            let (a, b) = range(rng, data.len());
            data.drain(a..b);
        }
        3 => {
            let (a, b) = range(rng, data.len());
            let piece = data[a..b].to_vec();
            let at = rng.below(data.len() + 1);
            data.splice(at..at, piece);
        }
        4 => {
            let crlf: Vec<usize> = data
                .windows(2)
                .enumerate()
                .filter(|(_, w)| *w == b"\r\n")
                .map(|(i, _)| i)
                .collect();
            let lf: Vec<usize> = data
                .iter()
                .enumerate()
                .filter(|&(i, &b)| b == b'\n' && (i == 0 || data[i - 1] != b'\r'))
                .map(|(i, _)| i)
                .collect();
            if !crlf.is_empty() && (lf.is_empty() || rng.below(2) == 0) {
                data.remove(crlf[rng.below(crlf.len())]);
            } else if !lf.is_empty() {
                data.insert(lf[rng.below(lf.len())], b'\r');
            }
        }
        _ => {
            let a = rng.below(data.len() + 1);
            let b = rng.below(other.len() + 1);
            data.truncate(a);
            data.extend_from_slice(&other[b..]);
        }
    }
    data.truncate(MAX_LEN);
}

#[test]
fn mutated_vectors_pass_the_audit() {
    let cases: usize = if cfg!(debug_assertions) {
        20_000
    } else {
        200_000
    };
    let seed = seed_of("ep9_http mutation v1");
    println!("mutation: {cases} cases, seed {seed:#018x}");
    let seeds = seeds();
    assert!(seeds.len() > 100, "{} seed inputs", seeds.len());
    let has_head = |d: &Vec<u8>| {
        audit::run(Limits::default(), d, &[d])
            .is_ok_and(|s| s.iter().any(|s| matches!(s, audit::Step::Head { .. })))
    };
    let good: Vec<&Vec<u8>> = seeds.iter().filter(|d| has_head(d)).collect();
    assert!(good.len() > 50, "{} seed inputs with a head", good.len());
    let mut rng = Rng::new(seed);
    let start = Instant::now();
    let guard = Duration::from_secs(300);
    let (mut heads, mut rejects) = (0usize, 0usize);
    for n in 0..cases {
        if n.is_multiple_of(1000) {
            assert!(
                start.elapsed() < guard,
                "time guard: {n} cases in {:?}",
                start.elapsed()
            );
        }
        let mut data = if rng.below(2) == 0 {
            good[rng.below(good.len())].clone()
        } else {
            seeds[rng.below(seeds.len())].clone()
        };
        let other = &seeds[rng.below(seeds.len())];
        for _ in 0..1 + rng.below(4) {
            edit(&mut rng, &mut data, other);
        }
        let mut limits = if n % 8 == 7 { TINY } else { Limits::default() };
        if n % 5 == 4 {
            limits.require_host = false;
        }
        let mut cuts: Vec<usize> = (0..rng.below(9))
            .map(|_| rng.below(data.len() + 1))
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let input = Input {
            limits,
            cuts,
            data: &data,
        };
        if let Err(e) = audit::check(&input) {
            panic!(
                "case {n} (seed {seed:#018x}): {e}\n  limits {:?}\n  cuts {:?}\n  input {}",
                input.limits,
                input.cuts,
                escape(&data, 4000)
            );
        }
        if let Ok(steps) = audit::run(limits, &data, &[&data]) {
            heads += steps
                .iter()
                .filter(|s| matches!(s, audit::Step::Head { .. }))
                .count();
            rejects += usize::from(matches!(steps.last(), Some(audit::Step::Reject(_))));
        }
    }
    println!(
        "mutation: {cases} cases in {:?}: {heads} heads, {rejects} rejects",
        start.elapsed()
    );
    // A mutation set that never gets past the head parser, or never refuses, tests little.
    assert!(
        heads > cases / 20 && rejects > cases / 4,
        "{heads} heads, {rejects} rejects"
    );
}

/// The fuzz input form decodes as the doc of `audit.rs` says.
#[test]
fn fuzz_input_form() {
    assert!(audit::decode(b"").is_none());
    assert!(audit::decode(b"\x00").is_none());
    let i = audit::decode(b"\x03\x02\x01\x00\x06\x00abc").expect("decodes");
    assert_eq!(i.limits.max_head, 256);
    assert!(!i.limits.require_host);
    assert_eq!(i.cuts, vec![1, 2]);
    assert_eq!(i.data, b"abc");
    // k = 9 is k mod 9 = 0 cuts.
    let i = audit::decode(b"\x00\x09GET").expect("decodes");
    assert!(i.cuts.is_empty() && i.limits.require_host && i.limits.max_head == 16_384);
    assert_eq!(i.data, b"GET");
    // Too few offset bytes.
    assert!(audit::decode(b"\x00\x02\x01\x00\x01").is_none());
    audit::check_raw(b"\x00\x03\x01\x00\x05\x00\x09\x00GET / HTTP/1.1\r\nHost: a\r\n\r\n")
        .expect("a clean input");
}

/// The audit can fail (a control): a plain reading of each vector input with the audit's own
/// checks (`audit::plain_read`, no `Conn`) ends as the wants of the case end. A case that ends
/// in `reject` must be refused; a case that ends in `needmore` or `close` must not be, and must
/// end the same way. Then the whole audit passes on each vector input, fed whole and in 2 cuts.
#[test]
fn the_audit_reads_each_vector_as_its_wants() {
    let start = Instant::now();
    let guard = Duration::from_secs(60);
    let cases = all_cases();
    assert!(cases.len() > 250, "{} vector cases", cases.len());
    let mut fails = Vec::new();
    for (file, case) in &cases {
        let lim = *Conn::new(case.limits).limits();
        let plain = audit::plain_read(&case.input, &lim);
        let same = match (case.want.last(), &plain) {
            (Some(Item::Reject(_)), Err(_)) => true,
            (Some(Item::NeedMore), Ok(End::NeedMore)) | (Some(Item::Close), Ok(End::Close)) => true,
            _ => false,
        };
        if !same {
            fails.push(format!(
                "{file} {}: the wants end {:?}, the plain reading gives {plain:?}",
                case.name,
                case.want.last()
            ));
        }
        let n = case.input.len();
        let mut cuts = vec![n / 3, 2 * n / 3];
        cuts.dedup();
        let input = Input {
            limits: case.limits,
            cuts,
            data: &case.input,
        };
        if let Err(e) = audit::check(&input) {
            fails.push(format!("{file} {}: the audit: {e}", case.name));
        }
        assert!(
            start.elapsed() < guard,
            "time guard after {file} {}",
            case.name
        );
    }
    assert!(
        fails.is_empty(),
        "{} of {} cases:\n{}",
        fails.len(),
        cases.len(),
        fails.join("\n")
    );
}
