// ep9 code, not ported from ada-url (R38 sections 9.5 and 9.6: fast = general, phase U5a).

//! Fast = general (R38 section 9.6, the done line of U5a): each fast path of `src/fast.rs`
//! gives the result of the general parser, byte for byte, or declines; each `can_parse` front
//! gives the result of the validation-only parse, or declines.
//!
//! ```text
//!  l1_data_through_both_paths   every string of the L1 data files of the pin (the inputs,
//!                               bases and hrefs of the 4 urltestdata files, the hrefs, new
//!                               values and expected getters of the 2 setter files, the
//!                               inputs and outputs of IdnaTestV2.json, IdnaTestV2-removed
//!                               .json, toascii.json and verifydnslength_tests.json): alone,
//!                               as "https://" + s + "/x" and "http://" + s, against the
//!                               BASES; each urltestdata input against its base, each setter
//!                               value against its href
//!  seeded_fast_equals_general   200,000 inputs of the mutator of mutation.rs (its own seed)
//!                               from those strings, "https://" + s + "/x" for each of them
//!                               that is ASCII, and ada's 35 simple-absolute seeds; odd ones
//!                               against a base, every 8th with a limit
//!  simple_absolute_fuzz         ada tests/basic_fuzzer.cpp:235-395: its 35 seeds, its counter
//!                               mutator (80,000 trials) and its roller (each byte of each
//!                               seed set to 0 ..= 254); ada compares its 2 URL types, the port
//!                               the fast and the general path, with ada's invariants
//!  corpus_file                  EP9_URL_FAST_CORPUS: the url.jsonl of a differential run (b)
//!                               (tools/url-ref/run-b.py); a skip line when it is not set
//!  can_parse_over_the_limit     an input over the limit gives false with no front run (the
//!                               front counter of lib.rs, a cfg(test) thread local)
//!
//!  the compare of one input     parse (the fast entries on) = the general parser alone: both
//!                               fail, or the href, the 8 offsets, the scheme type, the opaque
//!                               path flag, the limit and the host type are equal, and the 2
//!                               are equal as a whole Url (==);
//!                               parse_or_same = the general parser too: Parsed::Same has the
//!                               input as the general href, its 8 offsets and its scheme type
//!                               (with and without a base); Parsed::Url is the general Url;
//!                               the fast entry of the parse, and with a base the relative path
//!                               alone too: a hit is valid and ASCII and equals the general
//!                               result (or the general parse fails at the limit and the hit is
//!                               over it); a hit that the simple absolute path gives as an input
//!                               hit (lever UP-31: the parse makes its Url from the input) has
//!                               the input as the general href
//!  the compare of can_parse     can_parse_with = the general can_parse = the parses (the base
//!                               first); each front that decides = the validation-only parse
//!                               = parse (the default limit)
//!  a failure                    one line: the test, the seed or the source, the index and
//!                               the check; no byte of the case (mutation.rs, "No case bytes
//!                               in the log"); EP9_URL_SHOW_CASES=1 adds them
//! ```
//!
//! **Crate-private calls.** Unlike the other files of this folder, this one calls crate
//! items that no public item gives: `parser::parse_url_body::<_, false>` (the general parser
//! with no fast entry), the fast paths of `fast.rs` alone, and `can_parse_general` and
//! `can_parse_front` of `lib.rs`. The fuzz targets `url_fast_paths` and `url_can_parse` make
//! the same compares through the `cfg(fuzzing)` hooks of `lib.rs`.

use std::collections::BTreeSet;
use std::path::Path;

use super::json::{self, Json};
use super::mutation::{Failure, Rng, mutate, run_checks};
use super::{read_json, urltestdata_cases, utf8, wpt_dir};
use crate::url::Flow;
use crate::{Options, Parsed, Url, can_parse_with, fast, parse, parse_with, parser};

/// The body of table url-scan for this process (the 2 fast paths take it).
fn scan_body() -> crate::simd::Picked {
    crate::simd::pick(crate::simd::Table::Scan)
}

/// The seed of the seeded test (not the seed of mutation.rs: other inputs).
const SEED: u64 = 0x5EED_0038_0005_0A0A;

/// The number of seeded inputs (the count of the seeded test of R38 section 9.5).
const INPUTS: usize = 200_000;

/// The fixed bases: special with a path, a port, credentials, an empty path, a query and a
/// fragment (ada's fuzz/parse.cc base first); IPv4 and IPv6 hosts (the host type of a
/// relative hit); and the bases the relative path does not take (file, not special, opaque).
const BASES: [&str; 12] = [
    "https://example.com/a/b/c?query#hash",
    "http://example.org/foo/bar",
    "http://user:pass@example.org:81/dir/file?q",
    "https://example.com",
    "ws://h/dir/",
    "ftp://h/a?",
    "http://h/a#",
    "http://1.2.3.4/a/b",
    "http://[::1]/a",
    "file:///C:/dir/file",
    "non-spec:/a/b",
    "mailto:x",
];

/// The L1 data files whose strings the test takes (module docs).
const DATA_FILES: [&str; 10] = [
    "urltestdata.json",
    "urltestdata-javascript-only.json",
    "ada_extra_urltestdata.json",
    "ada_long_urltestdata.json",
    "setters_tests.json",
    "ada_extra_setters_tests.json",
    "IdnaTestV2.json",
    "IdnaTestV2-removed.json",
    "toascii.json",
    "verifydnslength_tests.json",
];

/// What the compares saw: the hits of each fast path and the fronts that decided, so a test
/// can check that its inputs reach each path.
#[derive(Debug, Default)]
struct Counts {
    compares: usize,
    absolute_hits: usize,
    /// The absolute hits whose href is the input (`fast::Hit::Input`, lever UP-31).
    input_hits: usize,
    /// The absolute hits of an input with a base (step C4).
    absolute_with_base: usize,
    /// The parses that gave `Parsed::Same` (step C1).
    same: usize,
    relative_hits: usize,
    front_decided: usize,
}

/// Fast = general for one URL: the href, the offsets, the scheme type, the opaque path flag,
/// the limit, the host type, then the whole `Url` (`==`).
fn same_url(fast: &Url, general: &Url) -> Result<(), Failure> {
    let detail = || {
        format!(
            "fast:\n{}\ngeneral:\n{}",
            fast.to_diagram(),
            general.to_diagram()
        )
    };
    if fast.buffer != general.buffer {
        return Err(Failure::new("the href", detail()));
    }
    if fast.components != general.components {
        return Err(Failure::new("the 8 offsets", detail()));
    }
    if fast.scheme_type != general.scheme_type {
        return Err(Failure::new("the scheme type", detail()));
    }
    if fast.has_opaque_path != general.has_opaque_path {
        return Err(Failure::new("the opaque path flag", detail()));
    }
    if fast.max_len != general.max_len {
        return Err(Failure::new("the limit of the Url", detail()));
    }
    if fast.host_type != general.host_type {
        return Err(Failure::new("the host type", detail()));
    }
    if fast != general {
        return Err(Failure::new("the whole Url (==)", detail()));
    }
    Ok(())
}

/// The compare of one input against an optional base URL with the limit `max` (module docs).
fn compare(input: &[u8], base: Option<&Url>, max: u32, counts: &mut Counts) -> Result<(), Failure> {
    counts.compares += 1;
    let general = parser::parse_url_body::<true, false>(input, base, max, Flow::new());
    let full = parser::parse_url_impl::<true>(input, base, max);
    match (&full, &general) {
        (Ok(f), Ok(g)) => same_url(f, g)?,
        (Err(_), Err(_)) => {}
        (f, g) => {
            return Err(Failure::new(
                "parse = the general parser (Ok or Err)",
                format!("parse ok {}, general ok {}", f.is_ok(), g.is_ok()),
            ));
        }
    }
    compare_or_same(input, base, max, &general, counts)?;
    // The fast paths have no input length check of their own (the parse checks it first).
    if input.len() as u64 > u64::from(max) {
        return Ok(());
    }
    if let Some(base) = base
        && let Some(hit) = fast::try_parse_simple_relative(scan_body(), input, base, Flow::new())
    {
        counts.relative_hits += 1;
        compare_hit(&hit.url(base, input, max), max, &general)?;
    }
    // The form the parse takes (lever UP-31): an input hit makes its href from the input.
    let absolute = fast::simple_absolute_hit(scan_body(), input, max, Flow::new());
    let entry = parser::fast_entry(scan_body(), input, base, max, &Flow::new());
    if absolute.is_some() {
        counts.absolute_hits += 1;
        counts.absolute_with_base += usize::from(base.is_some());
        // The input decides, not the base: with one or without, the entry takes this path.
        if entry != absolute {
            return Err(Failure::new(
                "the entry takes an absolute hit",
                String::new(),
            ));
        }
    }
    let Some(entry) = entry else {
        return Ok(());
    };
    let is_input = matches!(entry, fast::Hit::Input(_));
    let hit = entry.into_url(input, max);
    if is_input {
        counts.input_hits += 1;
        if !matches!(&general, Ok(g) if g.buffer.as_slice() == input) {
            return Err(Failure::new(
                "an input hit: the general href is the input",
                hit.to_diagram(),
            ));
        }
    }
    compare_hit(&hit, max, &general)
}

/// [`parser::parse_or_same`] = the general parser (module docs).
fn compare_or_same(
    input: &[u8],
    base: Option<&Url>,
    max: u32,
    general: &Result<Url, crate::ParseError>,
    counts: &mut Counts,
) -> Result<(), Failure> {
    match (parser::parse_or_same(input, base, max), general) {
        (Err(_), Err(_)) => Ok(()),
        (Ok(Parsed::Url(url)), Ok(general)) => same_url(&url, general),
        (
            Ok(Parsed::Same {
                components,
                scheme_type,
            }),
            Ok(general),
        ) => {
            counts.same += 1;
            if general.buffer.as_slice() == input
                && components == general.components
                && scheme_type == general.scheme_type
            {
                return Ok(());
            }
            Err(Failure::new(
                "Parsed::Same = the general parser",
                format!("{components:?} {scheme_type:?}\n{}", general.to_diagram()),
            ))
        }
        (or_same, general) => Err(Failure::new(
            "parse_or_same = the general parser (Ok or Err)",
            format!(
                "parse_or_same ok {}, general ok {}",
                or_same.is_ok(),
                general.is_ok()
            ),
        )),
    }
}

/// A hit of a fast path = the general parser (module docs).
fn compare_hit(
    hit: &Url,
    max: u32,
    general: &Result<Url, crate::ParseError>,
) -> Result<(), Failure> {
    if !hit.buffer.is_ascii() || !hit.validate() {
        return Err(Failure::new("a hit is ASCII and valid", hit.to_diagram()));
    }
    match general {
        Ok(general) => same_url(hit, general),
        Err(_) if hit.buffer.len() as u64 > u64::from(max) => Ok(()),
        Err(_) => Err(Failure::new(
            "a hit where the general parser fails",
            hit.to_diagram(),
        )),
    }
}

/// The compare of `can_parse` for one input against an optional base text (module docs).
fn compare_can_parse(
    input: &[u8],
    base: Option<&[u8]>,
    options: &Options,
    counts: &mut Counts,
) -> Result<(), Failure> {
    let can = can_parse_with(input, base, options);
    let general = crate::can_parse_general(input, base, options.max_input_length);
    if can != general {
        return Err(Failure::new(
            "can_parse_with = the general can_parse",
            format!("can_parse_with {can}, general {general}"),
        ));
    }
    let parses = match base {
        None => parse_with(input, None, options).is_ok(),
        Some(base) => parse_with(base, None, options)
            .and_then(|base| parse_with(input, Some(&base), options))
            .is_ok(),
    };
    if can != parses {
        return Err(Failure::new(
            "can_parse_with = the parses",
            format!("can_parse_with {can}, parse {parses}"),
        ));
    }
    let fronts = [
        (
            "try_can_parse_clean_http",
            fast::try_can_parse_clean_http(input),
        ),
        (
            "try_can_parse_absolute_fast",
            fast::try_can_parse_absolute_fast(input),
        ),
    ];
    if fronts.iter().all(|(_, r)| r.is_none()) {
        return Ok(());
    }
    counts.front_decided += 1;
    let validation_only = parser::parse_url_impl::<false>(input, None, u32::MAX).is_ok();
    let parse_ok = parser::parse_url_impl::<true>(input, None, u32::MAX).is_ok();
    for (name, r) in fronts {
        if let Some(r) = r
            && (r != validation_only || r != parse_ok)
        {
            return Err(Failure::new(
                &format!("{name} = the validation-only parse = parse"),
                format!("{name} {r}, validation-only {validation_only}, parse {parse_ok}"),
            ));
        }
    }
    Ok(())
}

/// The log line of a failed case (module docs).
fn failure_line(
    test: &str,
    at: &str,
    failure: &Failure,
    shown: Option<(&[u8], Option<&[u8]>)>,
) -> String {
    let mut line = format!("{test} {at}: {}", failure.check);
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

/// Whether a failure line may show the case (`EP9_URL_SHOW_CASES=1`).
fn show_cases() -> bool {
    std::env::var("EP9_URL_SHOW_CASES").is_ok_and(|v| v == "1")
}

/// Every string value of a JSON value, in order (object keys are not taken).
fn strings_of(value: &Json, out: &mut Vec<Vec<u8>>) {
    match value {
        Json::String(units) => out.push(utf8(units)),
        Json::Array(items) => items.iter().for_each(|item| strings_of(item, out)),
        Json::Object(members) => members.iter().for_each(|(_, v)| strings_of(v, out)),
        _ => {}
    }
}

/// The L1 strings of the module docs, each once, in file order (also the corpus of the SIMD
/// twin test, `simd_twin.rs`).
pub(super) fn l1_strings(dir: &Path) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    for file in DATA_FILES {
        strings_of(&read_json(dir, file), &mut all);
    }
    let mut seen = BTreeSet::new();
    all.retain(|s| seen.insert(s.clone()));
    all
}

/// The fixed bases, parsed.
fn base_urls() -> Vec<(Vec<u8>, Url)> {
    BASES
        .iter()
        .map(|b| (b.as_bytes().to_vec(), parse(b.as_bytes(), None).unwrap()))
        .collect()
}

/// A runner of compares that collects at most 20 failure lines.
struct Runner {
    test: &'static str,
    show: bool,
    counts: Counts,
    failures: Vec<String>,
}

impl Runner {
    fn new(test: &'static str) -> Runner {
        Runner {
            test,
            show: show_cases(),
            counts: Counts::default(),
            failures: Vec::new(),
        }
    }

    /// The compares of one input: the parse against `base` (a text and its URL) with
    /// `options`, then can_parse.
    fn input(
        &mut self,
        at: &dyn Fn() -> String,
        input: &[u8],
        base: Option<(&[u8], &Url)>,
        options: &Options,
    ) {
        if self.failures.len() >= 20 {
            return;
        }
        let counts = &mut self.counts;
        let result = run_checks(!self.show, || {
            compare(input, base.map(|b| b.1), options.max_input_length, counts)?;
            compare_can_parse(input, base.map(|b| b.0), options, counts)
        });
        if let Err(failure) = result {
            self.failures.push(failure_line(
                self.test,
                &at(),
                &failure,
                self.show.then_some((input, base.map(|b| b.0))),
            ));
        }
    }

    /// The end of a test: no failure.
    fn finish(self) -> Counts {
        println!(
            "{}: {:?}, {} fail",
            self.test,
            self.counts,
            self.failures.len()
        );
        assert!(
            self.failures.is_empty(),
            "fast = general failure(s) (the first 20 at most):\n{}",
            self.failures.join("\n")
        );
        self.counts
    }
}

#[test]
fn l1_data_through_both_paths() {
    let Some(dir) = wpt_dir("l1_data_through_both_paths") else {
        return;
    };
    let strings = l1_strings(&dir);
    assert!(strings.len() > 5_000, "{}", strings.len());
    let bases = base_urls();
    let default = Options::default();
    let mut run = Runner::new("l1_data_through_both_paths");
    for (i, s) in strings.iter().enumerate() {
        let at = || format!("string #{i}");
        run.input(&at, s, None, &default);
        for (prefix, suffix) in [(&b"https://"[..], &b"/x"[..]), (b"http://", b"")] {
            let wrapped = [prefix, s.as_slice(), suffix].concat();
            run.input(&at, &wrapped, None, &default);
        }
        for (text, url) in &bases {
            run.input(&at, s, Some((text, url)), &default);
        }
    }
    // Each urltestdata input against its base; each setter value against its href.
    for (file, _) in super::URLTESTDATA_FILES {
        for case in urltestdata_cases(&dir, file) {
            let Some(base) = case.base else { continue };
            let Ok(base_url) = parse(&base, None) else {
                continue;
            };
            let at = || format!("{file} #{}", case.index);
            run.input(&at, &case.input, Some((&base, &base_url)), &default);
        }
    }
    for file in ["setters_tests.json", "ada_extra_setters_tests.json"] {
        let Json::Object(categories) = read_json(&dir, file) else {
            panic!("{file}: not an object");
        };
        for (key, cases) in &categories {
            let Some(cases) = cases.as_array() else {
                continue;
            };
            for (index, case) in cases.iter().enumerate() {
                let text = |k: &str| case.get(k).and_then(Json::as_units).map(utf8);
                let (Some(href), Some(value)) = (text("href"), text("new_value")) else {
                    continue;
                };
                let Ok(href_url) = parse(&href, None) else {
                    continue;
                };
                let at = || format!("{file} {} #{index}", String::from_utf16_lossy(key));
                run.input(&at, &value, Some((&href, &href_url)), &default);
            }
        }
    }
    let counts = run.finish();
    // The data reach each path (about half of the counts at U5a).
    assert!(counts.absolute_hits > 1_500, "{counts:?}");
    assert!(counts.input_hits > 0, "{counts:?}");
    assert!(counts.absolute_with_base > 0, "{counts:?}");
    assert!(counts.same > 0, "{counts:?}");
    assert!(counts.relative_hits > 6_000, "{counts:?}");
    assert!(counts.front_decided > 20_000, "{counts:?}");
}

#[test]
fn seeded_fast_equals_general() {
    let Some(dir) = wpt_dir("seeded_fast_equals_general") else {
        return;
    };
    let mut corpus = l1_strings(&dir);
    let wrapped: Vec<Vec<u8>> = corpus
        .iter()
        .filter(|s| s.is_ascii())
        .map(|s| [&b"https://"[..], s, b"/x"].concat())
        .collect();
    corpus.extend(wrapped);
    corpus.extend(SIMPLE_ABSOLUTE_SEEDS.iter().map(|s| s.as_bytes().to_vec()));
    let mut bases = base_urls();
    for (file, _) in super::URLTESTDATA_FILES {
        for case in urltestdata_cases(&dir, file) {
            if let Some(base) = case.base
                && !bases.iter().any(|(b, _)| *b == base)
                && let Ok(url) = parse(&base, None)
            {
                bases.push((base, url));
            }
        }
    }
    let mut rng = Rng(SEED);
    let mut run = Runner::new("seeded_fast_equals_general");
    for i in 0..INPUTS {
        let input = mutate(&mut rng, &corpus);
        let base = (i % 2 == 1).then(|| {
            let (text, url) = &bases[rng.below(bases.len())];
            (text.as_slice(), url)
        });
        let options = if i % 8 == 7 {
            Options {
                max_input_length: rng.below(input.len() * 2 + 32) as u32,
            }
        } else {
            Options::default()
        };
        let at = || format!("seed {SEED:#x} #{i} limit {}", options.max_input_length);
        run.input(&at, &input, base, &options);
    }
    let counts = run.finish();
    assert!(counts.absolute_hits > 4_000, "{counts:?}");
    assert!(counts.input_hits > 0, "{counts:?}");
    assert!(counts.absolute_with_base > 1_000, "{counts:?}");
    assert!(counts.same > 1_000, "{counts:?}");
    assert!(counts.relative_hits > 2_000, "{counts:?}");
    assert!(counts.front_decided > 50_000, "{counts:?}");
}

/// ada's `kSimpleAbsoluteSeeds` (`tests/basic_fuzzer.cpp:234-270`); where ada names a real
/// site, an example name stands in (`www.example.org`, the `.invalid` top-level domain).
const SIMPLE_ABSOLUTE_SEEDS: [&str; 35] = [
    "https://example.com",
    "https://example.com/",
    "https://example.com/path",
    "https://example.com/path?q=1",
    "https://example.com/path#frag",
    "https://example.com/?q=1#frag",
    "http://www.example.com/file.js",
    "https://www.example.org/imghp?hl=en&tab=wi",
    "http://WWW.Example.COM/file.js",
    "https://example.com/continue=https%3A%2F%2Fexample.com%2F",
    "http://192.168.0.1/x",
    "http://0x7f.0.0.1/",
    "https://user:pass@example.com/x",
    "https://example.com:8080/x",
    "https://example.com:0080/x",
    "http://example.com:0080/x",
    "https://example.com:000/x",
    "http://foo.0xffffffff/",
    "http://@19%2E68.1.10.",
    "http://19%2E68.1.10.",
    "http://0xffffffff.",
    "http://example.0x/",
    "https://example.com/a/./b/../c",
    "https://example.com/foo/%2e",
    "https://example.com/foo/%2e%2e",
    "https://xn--nxasmq6b.invalid/",
    "https://example.com/path with space",
    "https://example.com/path\twith\ttab",
    "http://example.com\\path",
    "https://example.com?",
    "https://example.com#",
    "https://",
    "http://",
    "https://a",
    "http://a.b.c.d.e.f.g/",
];

/// ada's `check_simple_absolute_invariants` (`tests/basic_fuzzer.cpp:272-298`): the href size,
/// the href parses again, to itself.
fn simple_absolute_invariants(url: &Url) -> Result<(), Failure> {
    if url.get_href_size() != url.buffer.len() {
        return Err(Failure::new(
            "get_href_size = the href length",
            url.to_diagram(),
        ));
    }
    match parse(&url.buffer, None) {
        Ok(again) if again.buffer == url.buffer => Ok(()),
        Ok(again) => Err(Failure::new(
            "the href is idempotent",
            format!("{:?} -> {:?}", url.href(), again.href()),
        )),
        Err(_) => Err(Failure::new(
            "the href parses again",
            url.href().to_string(),
        )),
    }
}

/// One input of ada's simple-absolute fuzzers: fast = general, then ada's invariants on a URL
/// that parses. `Ok(true)` when it parses.
fn simple_absolute_case(input: &[u8], counts: &mut Counts) -> Result<bool, Failure> {
    compare(input, None, u32::MAX, counts)?;
    compare_can_parse(input, None, &Options::default(), counts)?;
    match parse(input, None) {
        Ok(url) => simple_absolute_invariants(&url).map(|()| true),
        Err(_) => Ok(false),
    }
}

/// ada `simple_absolute_fuzz` (`tests/basic_fuzzer.cpp:300-376`): `n` trials from the seeds,
/// each with 1 to 6 counter-driven edits (set a byte, erase a byte, insert a special, append a
/// tail, swap the scheme prefix). Returns the URLs that parsed.
fn simple_absolute_fuzz(run: &mut Runner, n: usize, seed: u64) -> usize {
    const SPECIALS: [u8; 17] = *b":@/\\?#.%0xA[] \t\n\r";
    const TAILS: [&[u8]; 10] = [
        b"/", b"?q=1", b"#f", b"/./x", b"/../y", b"/%2e", b":80", b"@u", b"0", b"xn--a",
    ];
    const PREFIXES: [&[u8]; 6] = [
        b"http://",
        b"https://",
        b"HTTP://",
        b"Https://",
        b"http:",
        b"https:",
    ];
    let nseeds = SIMPLE_ABSOLUTE_SEEDS.len() as u64;
    let mut counter = seed;
    let mut checked = 0;
    for trial in 0..n as u64 {
        let mut copy = SIMPLE_ABSOLUTE_SEEDS[((seed + trial) % nseeds) as usize]
            .as_bytes()
            .to_vec();
        let muts = 1 + (counter * 17) % 6;
        let mut m = 0;
        while m < muts && !copy.is_empty() {
            let len = copy.len() as u64;
            match (counter * 31 + m) % 5 {
                0 => copy[((counter * 13) % len) as usize] = ((counter * 71117 + m) & 0xFF) as u8,
                1 => {
                    if copy.len() > 1 {
                        copy.remove(((counter * 11) % len) as usize);
                    }
                }
                2 => {
                    let c = SPECIALS[((counter * 7 + m) % 17) as usize];
                    copy.insert(((counter * 3) % (len + 1)) as usize, c);
                }
                3 => copy.extend_from_slice(TAILS[((counter + m) % 10) as usize]),
                _ => {
                    if copy.starts_with(b"http")
                        && let Some(pos) = copy.windows(3).position(|w| w == b"://")
                    {
                        copy.drain(..pos + 3);
                    }
                    copy.splice(0..0, PREFIXES[((counter + m) % 6) as usize].iter().copied());
                }
            }
            counter += 1;
            m += 1;
        }
        let counts = &mut run.counts;
        match run_checks(!run.show, || simple_absolute_case(&copy, counts)) {
            Ok(parsed) => checked += usize::from(parsed),
            Err(failure) => {
                if run.failures.len() < 20 {
                    run.failures.push(failure_line(
                        run.test,
                        &format!("trial {trial}"),
                        &failure,
                        run.show.then_some((copy.as_slice(), None)),
                    ));
                }
            }
        }
    }
    checked
}

/// ada `simple_absolute_roller_fuzz` (`tests/basic_fuzzer.cpp:378-411`): each byte of each
/// seed set to each value 0 ..= 254. Returns the URLs that parsed.
fn simple_absolute_roller_fuzz(run: &mut Runner) -> usize {
    let mut valid = 0;
    for (s, seed) in SIMPLE_ABSOLUTE_SEEDS.iter().enumerate() {
        let mut copy = seed.as_bytes().to_vec();
        for index in 0..copy.len() {
            let orig = copy[index];
            for value in 0..255u8 {
                copy[index] = value;
                let counts = &mut run.counts;
                match run_checks(!run.show, || simple_absolute_case(&copy, counts)) {
                    Ok(parsed) => valid += usize::from(parsed),
                    Err(failure) => {
                        if run.failures.len() < 20 {
                            run.failures.push(failure_line(
                                run.test,
                                &format!("seed {s} byte {index} value {value}"),
                                &failure,
                                run.show.then_some((copy.as_slice(), None)),
                            ));
                        }
                    }
                }
            }
            copy[index] = orig;
        }
    }
    valid
}

#[test]
fn simple_absolute_fuzz_and_roller() {
    let mut run = Runner::new("simple_absolute_fuzz");
    let checked = simple_absolute_fuzz(&mut run, 80_000, 0);
    let valid = simple_absolute_roller_fuzz(&mut run);
    println!("simple_absolute_fuzz: {checked} successful parses; roller: {valid} valid cases");
    let counts = run.finish();
    assert!(checked > 20_000, "{checked}");
    assert!(valid > 45_000, "{valid}");
    assert!(counts.absolute_hits > 30_000, "{counts:?}");
    assert!(counts.input_hits > 0, "{counts:?}");
}

/// `can_parse_with` checks the input length before the fronts (fast.rs docs), so a front does
/// not scan an input over the limit; the answer is false either way.
#[test]
fn can_parse_over_the_limit() {
    let options = Options {
        max_input_length: 64,
    };
    let long_host = [b"http://".as_slice(), &[b'a'; 4096]].concat();
    let spaces = vec![b' '; 4096];
    let at_limit = [b"http://".as_slice(), &[b'a'; 56], b"/"].concat();
    let over_limit = [b"http://".as_slice(), &[b'a'; 57], b"/"].concat();
    for input in [&long_host, &spaces, &over_limit] {
        let runs = crate::front_runs();
        assert!(!can_parse_with(input, None, &options), "{}", input.len());
        assert_eq!(crate::front_runs(), runs, "a front ran: {}", input.len());
    }
    // A front decides the 2 URLs (it scans each to its end), so only the order of the checks
    // keeps it off them.
    assert_eq!(crate::can_parse_front(&over_limit), Some(true));
    assert!(crate::can_parse_front(&long_host).is_some());
    // At the limit the fronts run (and the counter counts them).
    let runs = crate::front_runs();
    assert!(can_parse_with(&at_limit, None, &options));
    assert_eq!(crate::front_runs(), runs + 1);
}

/// The url.jsonl of a differential run (b) (`EP9_URL_FAST_CORPUS`): each line a JSON string
/// (the input) or an array of 2 strings (input, base), urldiff's url mode. The U5a done line
/// runs it on the corpus of the U2 run (R38 section 9.4, "the same corpus").
#[test]
fn corpus_file() {
    let Ok(path) = std::env::var("EP9_URL_FAST_CORPUS") else {
        println!("corpus_file: skipped (EP9_URL_FAST_CORPUS is not set)");
        return;
    };
    let text = std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let default = Options::default();
    let mut run = Runner::new("corpus_file");
    let mut lines = 0;
    for (n, line) in text.split(|&b| b == b'\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        lines += 1;
        let at = || format!("line {}", n + 1);
        let item = json::parse(line).unwrap_or_else(|e| panic!("line {}: {e}", n + 1));
        match &item {
            Json::String(units) => run.input(&at, &utf8(units), None, &default),
            Json::Array(pair) => {
                let (Some(input), Some(base)) = (
                    pair.first().and_then(Json::as_units).map(utf8),
                    pair.get(1).and_then(Json::as_units).map(utf8),
                ) else {
                    panic!("line {}: not [input, base]", n + 1);
                };
                match parse(&base, None) {
                    Ok(base_url) => run.input(&at, &input, Some((&base, &base_url)), &default),
                    Err(_) => run.input(&at, &input, None, &default),
                }
            }
            _ => panic!("line {}: neither a string nor an array", n + 1),
        }
    }
    println!("corpus_file: {lines} lines");
    run.finish();
}
