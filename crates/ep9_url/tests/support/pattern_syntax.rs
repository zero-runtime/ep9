// ep9 code, not ported from ada-url (R38 section 12.1, phase U6a: the tokenizer and pattern parser goldens, and the seeded form of section 9.5 for them).

//! The goldens of phase U6a (R38 section 12.1, done line "tokenizer and pattern parser goldens
//! pass"): the token lists, the part lists and the constructor string results that ada v4.1.1
//! gives, for the pattern strings of `urlpatterntestdata.json` (read from the checkout, as
//! every L1 file) and the inputs of [`EXTRA`]; then the seeded mutation test of U1c (R38
//! section 9.5) for the tokenizer and the 2 parsers.
//!
//! ```text
//!  input                                     key             kinds
//!  a component value of a pattern object     w<case>.<c>     tok tok-l parts-d parts-h parts-p
//!  a constructor string (a string pattern)   w<case>         ask ctor, and the 5 above
//!  an EXTRA input (a constructor string)     x<n>            ask ctor, and the 5 above
//!  a component of a ctor result of a key     <key>.ctor.<c>  the 5 above
//! ```
//!
//! `<case>` is the index of the case in the data file, `<c>` a component name, `<n>` the index
//! in `EXTRA`. A string that came before (as the same kind of input) is not taken again.
//!
//! The kinds, as one line `<key> <kind> <text>` each in `pattern_syntax.golden`:
//!
//! - `tok`, `tok-l`: the token list of `tokenize` (strict, lenient), as `TYPE:index"value"`
//!   words (the value as `escape_ascii`), or `ERR`.
//! - `parts-d`, `parts-h`, `parts-p`: the part list of `parse_pattern_string` with the default,
//!   hostname and pathname options and an encoding callback that keeps the value (ada's
//!   callbacks are the canonicalizers of U6b), as the count and then
//!   `{type modifier "name" "prefix" "value" "suffix"}` for each part, or `ERR`.
//! - `ctor`: the 8 components of the constructor string parser's result (`-` for one that is
//!   not there, else the value in quotes), or `ERR`.
//! - `ask`: ada's answer to the special scheme test of the constructor string parser
//!   (`compute_protocol_matches_special_scheme_flag`: compile the protocol component, then
//!   "protocol component matches a special scheme"; U6b's code) for each place where the
//!   parser can ask (a non-special pattern char `:` of the lenient token list), as
//!   `<length of the protocol string>:<1|0|E>` (E: the compile fails), or `-`. The test
//!   gives these answers to the port's parser (`parser.rs` module docs), and fails when the
//!   parser asks about a protocol string that has no answer.
//!
//! **No WPT text in the repo.** The text of a `w` line but `ask` is `#` and the FNV-1a 64 hash
//! of the text (16 hex digits): the golden holds no string of the data file, which is read
//! from the checkout, never copied (`PORT.md`). The `x` lines keep the text.
//!
//! **How the golden is made** (`PORT.md`, "The U6a goldens"): with
//! `EP9_URL_PATTERN_GOLDEN_LIST=<file>` the test writes the input list (`key`, `s` or `c`,
//! the hex of the input; one line each) and checks nothing; a driver on ada v4.1.1 (C++ with
//! the std regex provider, outside the repo: no C++ in the repo, plan 11 D9) prints the lines
//! of each input, the `<key>.ctor.<c>` lines from ada's own constructor result; then the `w`
//! texts are hashed.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use super::json::Json;
use super::mutation::{Failure, Rng, mutate, run_checks};
use super::{read_array, utf8, wpt_dir};
use crate::error::ParseError;
use crate::pattern::UrlPatternCompileComponentOptions as Options;
use crate::pattern::init::UrlPatternInit;
use crate::pattern::parser::{ConstructorStringParser, parse_pattern_string};
use crate::pattern::tokenizer::{TokenPolicy, TokenType, tokenize};

/// The data file and its case count (each an object). A count that differs is a reader bug or
/// a new pin (route ADA-BUMP).
const DATA_FILE: (&str, usize) = ("urlpatterntestdata.json", 369);

/// The golden (module docs).
const GOLDEN: &str = include_str!("pattern_syntax.golden");

/// The components of a URLPatternInit, in ada's order (`url_pattern_init.h`).
const COMPONENTS: [&str; 8] = [
    "protocol", "username", "password", "hostname", "port", "pathname", "search", "hash",
];

/// The kinds of a key with no constructor string, then the 2 more of one (module docs).
const SYNTAX_KINDS: [&str; 5] = ["tok", "tok-l", "parts-d", "parts-h", "parts-p"];
const CTOR_KINDS: [&str; 2] = ["ask", "ctor"];

/// The extra inputs, each taken as a constructor string (so as a pattern string too): the
/// strings of ada's tests of the tokenizer and the parsers (`wpt_urlpattern_tests.cpp`), the
/// K7 probes (`PORT.md`, "The K7 lines"), and the edges of the port's code (the UTF-8 decode,
/// the regexp and name errors, the bracket depth that wraps, the special scheme flag).
const EXTRA: &[&[u8]] = &[
    // ada's tests: parser_tokenize_basic_tests, parser_tokenize_malformed_utf8_progress,
    // nested_parens_patterns_rejected, grouped_part_keeps_braces_*, constructor_string_
    // unterminated_group, protocol_bare_colon_is_rejected, opaque_pathname_keeps_leading_
    // slashes, special_scheme_pathname_converts_backslash, string_input_without_base_must_
    // parse_alone (its first pathname with "user" for ada's plural: the repo text avoids the
    // form of a local home path).
    b"*",
    b"\x80*",
    b"/:id((.))",
    b"/((.))",
    b"/:id(a(b)c)",
    b"{-:e}?.example.com",
    b"{a:x}?",
    b"/a{/:b}?",
    b"{/9*}",
    b"/a{/9*}?",
    b"/a{/ab:id}?",
    b"https://example.com/a{",
    b"https://example.com/{",
    b"https://example.com{",
    b"https://example.com:80/a{",
    b"https://example.com/a?q{",
    b"https://example.com/a#f{",
    b"https://example.com/a{b}",
    b"\\:",
    b"\\:?",
    b"//x/y",
    b"//x/../y",
    b"/a\\\\b",
    b"/a/..\\\\b",
    b"/user/:id",
    b"/admin/*",
    b"*://*",
    // The K7 probes.
    b"file://example.com:0/",
    b"q='x'",
    b"/((?:a|ab)*)",
    // Names, regexps and modifiers.
    b"/foo/:bar",
    b"/:a?/:b*/:c+/:d",
    b":\xc3\xa9t\xc3\xa9/:_$1",
    b":",
    b"/:-",
    b"(",
    b"()",
    b"(?x)",
    b"(a(?:b))",
    b"(a\\)b)",
    b"(\xc3\xa9)",
    b"(a\xc3)",
    b"((a)",
    b"(\\",
    b"\\",
    b"a\\",
    b"{a:b(x)c}+",
    b"x{ab}y{}{}*",
    b"}",
    b"a}{",
    b"*?+",
    b"/([^\\/]+?)/(.*)/(\\d+)",
    b"([^\\.]+?)",
    // The UTF-8 decode (tokenizer module docs): overlong forms, an encoded surrogate, a value
    // above U+10FFFF, C0/C1, F5-FF, a lone continuation byte, a cut sequence.
    b"a\xe0\x80\x80b",
    b"a\xed\xa0\x80b",
    b"a\xf4\x90\x80\x80b",
    b"\xc0\xaf\xc1\xbf",
    b"\xf5\xff\xfe",
    b"\xe2\x82",
    b"\xf0\x9f\x98",
    b":a\x80b",
    // Constructor strings: protocols, authority, IPv6 brackets, the special scheme flag.
    b"https://u\\:x@example.com:8080/a/b?q=1#frag",
    b"https://u:x@example.com",
    b"https://[::1]:8080/x",
    b"https://]:8080/x",
    b"https://[[::1]]:8080/x",
    b"foo:8host?q",
    b"foo:8host#h",
    b"foo://8host?q",
    b"ab\\:cd",
    b"{a:b}c",
    b"(https|ftp)://example.com/x",
    b"(https|data)://example.com/x",
    b"(\\x):x",
    b"*:x?q",
    b"http{s}?://example.com/?q",
    b"https://example.com?q",
    b"https://example.com#h",
    b"https://example.com:8080",
    b"https://example.com:8080?q#h",
    b"data:text/plain,x",
    b"javascript:alert(1)",
    b"/foo?bar#baz",
    b"?q",
    b"#h",
    b"",
    b":x:y",
    b"a:b:c",
];

/// The kind of an input: `s` (the syntax kinds) or `c` (a constructor string: all kinds).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Syntax,
    Ctor,
}

/// The FNV-1a 64 hash of `text`, as `#` and 16 hex digits (module docs).
fn fnv(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("#{hash:016x}")
}

/// The `tok` and `tok-l` text (module docs).
fn tokens_text(input: &[u8], policy: TokenPolicy) -> String {
    match tokenize(input, policy) {
        Err(ParseError::Invalid) => "ERR".to_string(),
        Ok(tokens) => tokens
            .iter()
            .map(|t| {
                format!(
                    "{}:{}\"{}\"",
                    t.token_type.to_str(),
                    t.index,
                    t.value.escape_ascii()
                )
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The encoding callback of the goldens: the value as it is.
fn identity(value: &[u8]) -> Result<Vec<u8>, ParseError> {
    Ok(value.to_vec())
}

/// The `parts-*` text (module docs).
fn parts_text(input: &[u8], options: &Options) -> String {
    match parse_pattern_string(input, options, &mut identity) {
        Err(ParseError::Invalid) => "ERR".to_string(),
        Ok(parts) => {
            let mut text = parts.len().to_string();
            for p in &parts {
                let _ = write!(
                    text,
                    " {{{:?} {:?} \"{}\" \"{}\" \"{}\" \"{}\"}}",
                    p.part_type,
                    p.modifier,
                    p.name.escape_ascii(),
                    p.prefix.escape_ascii(),
                    p.value.escape_ascii(),
                    p.suffix.escape_ascii()
                );
            }
            text
        }
    }
}

/// The 8 components of a URLPatternInit, in ada's order.
fn components(init: &UrlPatternInit) -> [(&'static str, Option<&[u8]>); 8] {
    fn c(v: &Option<Vec<u8>>) -> Option<&[u8]> {
        v.as_deref()
    }
    [
        (COMPONENTS[0], c(&init.protocol)),
        (COMPONENTS[1], c(&init.username)),
        (COMPONENTS[2], c(&init.password)),
        (COMPONENTS[3], c(&init.hostname)),
        (COMPONENTS[4], c(&init.port)),
        (COMPONENTS[5], c(&init.pathname)),
        (COMPONENTS[6], c(&init.search)),
        (COMPONENTS[7], c(&init.hash)),
    ]
}

/// The `ctor` text (module docs).
fn ctor_text(result: &Result<UrlPatternInit, ParseError>) -> String {
    match result {
        Err(ParseError::Invalid) => "ERR".to_string(),
        Ok(init) => components(init)
            .iter()
            .map(|(_, v)| match v {
                None => "-".to_string(),
                Some(v) => format!("\"{}\"", v.escape_ascii()),
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The answers of an `ask` text: the protocol string's length, and the flag or `None` for E.
fn parse_ask(text: &str) -> Result<BTreeMap<usize, Option<bool>>, String> {
    let mut answers = BTreeMap::new();
    if text == "-" {
        return Ok(answers);
    }
    for word in text.split(' ') {
        let (len, answer) = word
            .split_once(':')
            .ok_or_else(|| format!("ask word {word:?}"))?;
        let len: usize = len.parse().map_err(|_| format!("ask word {word:?}"))?;
        let answer = match answer {
            "1" => Some(true),
            "0" => Some(false),
            "E" => None,
            _ => return Err(format!("ask word {word:?}")),
        };
        answers.insert(len, answer);
    }
    Ok(answers)
}

/// The constructor string parser on `input`, with the special scheme test answered from
/// `answers`; a question with no answer, or about a string that is not a start of the input,
/// is a problem (and the test's error).
fn run_ctor(
    input: &[u8],
    answers: &BTreeMap<usize, Option<bool>>,
    problems: &mut Vec<String>,
) -> Result<UrlPatternInit, ParseError> {
    ConstructorStringParser::parse(input, |protocol: &[u8]| {
        if !input.starts_with(protocol) {
            problems.push("asked about a protocol string that does not start the input".into());
            return Err(ParseError::Invalid);
        }
        match answers.get(&protocol.len()) {
            Some(Some(flag)) => Ok(*flag),
            Some(None) => Err(ParseError::Invalid),
            None => {
                problems.push(format!(
                    "asked about the protocol string of length {}, which has no answer",
                    protocol.len()
                ));
                Err(ParseError::Invalid)
            }
        }
    })
}

/// The golden: for each key, its kinds and texts, in file order of the keys.
fn read_golden() -> (Vec<String>, BTreeMap<String, BTreeMap<String, String>>) {
    let mut order = Vec::new();
    let mut golden: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (n, line) in GOLDEN.lines().enumerate() {
        if line.starts_with("# ") {
            continue;
        }
        let mut words = line.splitn(3, ' ');
        let (Some(key), Some(kind), Some(text)) = (words.next(), words.next(), words.next()) else {
            panic!("pattern_syntax.golden:{}: not `key kind text`", n + 1);
        };
        let kinds = golden.entry(key.to_string()).or_insert_with(|| {
            order.push(key.to_string());
            BTreeMap::new()
        });
        let old = kinds.insert(kind.to_string(), text.to_string());
        assert!(
            old.is_none(),
            "pattern_syntax.golden:{}: a repeated line",
            n + 1
        );
    }
    (order, golden)
}

/// The inputs of the data file (module docs): component values of a pattern object, and
/// string patterns as constructor strings; a string seen before as the same mode is left out.
fn data_inputs(dir: &Path) -> Vec<(String, Mode, Vec<u8>)> {
    let (file, count) = DATA_FILE;
    let cases = read_array(dir, file);
    assert_eq!(cases.len(), count, "{file}: the case count");
    let mut inputs = Vec::new();
    let mut seen: HashSet<(Mode, Vec<u8>)> = HashSet::new();
    let mut take = |key: String, mode: Mode, input: Vec<u8>| {
        if seen.insert((mode, input.clone())) {
            inputs.push((key, mode, input));
        }
    };
    for (i, case) in cases.iter().enumerate() {
        let pattern = case
            .get("pattern")
            .and_then(Json::as_array)
            .unwrap_or_else(|| panic!("{file} #{i}: no pattern array"));
        match pattern.first() {
            Some(Json::String(units)) => take(format!("w{i}"), Mode::Ctor, utf8(units)),
            Some(object @ Json::Object(_)) => {
                for c in COMPONENTS {
                    if let Some(units) = object.get(c).and_then(Json::as_units) {
                        take(format!("w{i}.{c}"), Mode::Syntax, utf8(units));
                    }
                }
            }
            // An empty pattern array (the constructor with no argument).
            None => {}
            Some(_) => panic!("{file} #{i}: a pattern that is neither a string nor an object"),
        }
    }
    inputs
}

/// The extra inputs, keyed `x<n>`.
fn extra_inputs() -> Vec<(String, Mode, Vec<u8>)> {
    EXTRA
        .iter()
        .enumerate()
        .map(|(n, input)| (format!("x{n}"), Mode::Ctor, input.to_vec()))
        .collect()
}

/// Compares the port's text of `kind` with the golden's (the hash for a `w` key but `ask`).
fn compare(
    key: &str,
    kind: &str,
    ours: &str,
    golden: &BTreeMap<String, BTreeMap<String, String>>,
    failures: &mut Vec<String>,
) {
    let Some(theirs) = golden.get(key).and_then(|kinds| kinds.get(kind)) else {
        failures.push(format!("{key} {kind}: no golden line"));
        return;
    };
    let same = match theirs.strip_prefix('#') {
        Some(_) => fnv(ours) == *theirs,
        None => ours == theirs,
    };
    if !same {
        failures.push(format!("{key} {kind}: port {ours}\n    ada  {theirs}"));
    }
}

/// The syntax kinds of `input` under `key`.
fn check_syntax(
    key: &str,
    input: &[u8],
    golden: &BTreeMap<String, BTreeMap<String, String>>,
    failures: &mut Vec<String>,
) {
    let texts = [
        tokens_text(input, TokenPolicy::Strict),
        tokens_text(input, TokenPolicy::Lenient),
        parts_text(input, &Options::DEFAULT),
        parts_text(input, &Options::HOSTNAME),
        parts_text(input, &Options::PATHNAME),
    ];
    for (kind, ours) in SYNTAX_KINDS.iter().zip(&texts) {
        compare(key, kind, ours, golden, failures);
    }
}

/// The goldens (module docs): every input against ada's lines, and every golden key checked.
#[test]
fn pattern_syntax_goldens() {
    let mut inputs = extra_inputs();
    let dir = wpt_dir("pattern_syntax_goldens");
    if let Some(dir) = &dir {
        inputs.extend(data_inputs(dir));
    }
    if let Ok(path) = std::env::var("EP9_URL_PATTERN_GOLDEN_LIST") {
        assert!(dir.is_some(), "the input list needs the data file");
        let mut list = String::new();
        for (key, mode, input) in &inputs {
            let mode = if *mode == Mode::Ctor { 'c' } else { 's' };
            let hex: String = input.iter().map(|b| format!("{b:02x}")).collect();
            let _ = writeln!(list, "{key}\t{mode}\t{hex}");
        }
        std::fs::write(&path, list).unwrap_or_else(|e| panic!("write {path}: {e}"));
        println!(
            "pattern_syntax_goldens: wrote {} inputs, checked nothing",
            inputs.len()
        );
        return;
    }

    let (order, golden) = read_golden();
    let mut failures = Vec::new();
    let mut checked: BTreeSet<String> = BTreeSet::new();
    let mut lines = 0usize;
    for (key, mode, input) in &inputs {
        check_syntax(key, input, &golden, &mut failures);
        let mut kinds: Vec<&str> = SYNTAX_KINDS.to_vec();
        if *mode == Mode::Ctor {
            kinds.extend(CTOR_KINDS);
            let ask = golden.get(key).and_then(|k| k.get("ask"));
            let answers = match ask.map(String::as_str).map(parse_ask) {
                Some(Ok(answers)) => answers,
                Some(Err(e)) => {
                    failures.push(format!("{key} ask: {e}"));
                    BTreeMap::new()
                }
                None => {
                    failures.push(format!("{key} ask: no golden line"));
                    BTreeMap::new()
                }
            };
            let mut problems = Vec::new();
            let result = run_ctor(input, &answers, &mut problems);
            for problem in problems {
                failures.push(format!("{key} ask: {problem}"));
            }
            compare(key, "ctor", &ctor_text(&result), &golden, &mut failures);
            if let Ok(init) = &result {
                for (c, value) in components(init) {
                    if let Some(value) = value {
                        let derived = format!("{key}.ctor.{c}");
                        check_syntax(&derived, value, &golden, &mut failures);
                        lines += SYNTAX_KINDS.len();
                        check_kinds(&derived, &SYNTAX_KINDS, &golden, &mut failures);
                        checked.insert(derived);
                    }
                }
            }
        }
        lines += kinds.len();
        check_kinds(key, &kinds, &golden, &mut failures);
        checked.insert(key.clone());
    }
    // Every golden key of the inputs that ran was checked (no `w` keys without the data).
    for key in &order {
        if (dir.is_some() || !key.starts_with('w')) && !checked.contains(key) {
            failures.push(format!("{key}: a golden key the test has no input for"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {lines} golden lines differ or are missing:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    );
    // The goldens hold every kind of result: a data file read that finds nothing passes no
    // line of it.
    let floor = if dir.is_some() { 3_000 } else { 1_000 };
    assert!(lines > floor, "{lines} golden lines");
    println!(
        "pattern_syntax_goldens: {} keys, {lines} lines equal",
        checked.len()
    );
}

/// The golden kinds of `key` are `kinds`.
fn check_kinds(
    key: &str,
    kinds: &[&str],
    golden: &BTreeMap<String, BTreeMap<String, String>>,
    failures: &mut Vec<String>,
) {
    let want: BTreeSet<&str> = kinds.iter().copied().collect();
    let have: BTreeSet<&str> = golden
        .get(key)
        .map(|k| k.keys().map(String::as_str).collect())
        .unwrap_or_default();
    if want != have {
        failures.push(format!("{key}: golden kinds {have:?}, want {want:?}"));
    }
}

/// The seed and size of the seeded mutation test (R38 section 9.5, the form of
/// `mutation.rs`).
const SEED: u64 = 0x5EED_0038_0006_0A01;
const INPUTS: usize = 100_000;

/// The checks of one mutated pattern: no panic (`run_checks`), and what ada's code gives on
/// any input. `Ok` tells whether the strict tokenize and the constructor string parse
/// succeeded.
fn pattern_checks(input: &[u8], answer: usize) -> Result<(bool, bool), Failure> {
    let fail = |check: &str, detail: String| Err(Failure::new(check, detail));
    let strict = tokenize(input, TokenPolicy::Strict);
    let Ok(lenient) = tokenize(input, TokenPolicy::Lenient) else {
        return fail("the lenient tokenize does not fail", String::new());
    };
    match lenient.last() {
        Some(t)
            if t.token_type == TokenType::End && t.index == input.len() && t.value.is_empty() => {}
        last => return fail("the last token is the end token", format!("{last:?}")),
    }
    for pair in lenient.windows(2) {
        if let [a, b] = pair
            && a.index >= b.index
        {
            return fail("the token indexes go up", format!("{a:?} {b:?}"));
        }
    }
    if let Ok(strict) = &strict
        && *strict != lenient
    {
        return fail(
            "a strict tokenize that succeeds gives the lenient list",
            format!("{strict:?}\n  {lenient:?}"),
        );
    }
    for options in [Options::DEFAULT, Options::HOSTNAME, Options::PATHNAME] {
        let parts = parse_pattern_string(input, &options, &mut identity);
        match (&strict, &parts) {
            (Err(_), Ok(_)) => {
                return fail(
                    "a pattern whose strict tokenize fails does not parse",
                    String::new(),
                );
            }
            (_, Ok(parts)) => {
                let mut names = HashSet::new();
                for p in parts {
                    if !p.name.is_empty() && !names.insert(p.name.clone()) {
                        return fail("the part names differ", format!("{parts:?}"));
                    }
                }
            }
            _ => {}
        }
    }
    let mut asked = Vec::new();
    let result = ConstructorStringParser::parse(input, |protocol: &[u8]| {
        asked.push(input.starts_with(protocol));
        match answer {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ParseError::Invalid),
        }
    });
    if asked.len() > 1 || asked.contains(&false) {
        return fail(
            "the special scheme test is asked once at most, about a start of the input",
            format!("{asked:?}"),
        );
    }
    match &result {
        Ok(_) if answer == 2 && !asked.is_empty() => {
            fail("the special scheme test's error passes out", String::new())
        }
        Ok(init) if init.hostname.is_some() && init.port.is_none() => {
            fail("a hostname comes with a port", format!("{init:?}"))
        }
        _ => Ok((strict.is_ok(), result.is_ok())),
    }
}

/// The seeded mutation test of the tokenizer and the 2 parsers: 100,000 inputs mutated from
/// the goldens' inputs with a fixed seed (the form of `mutation.rs`: a failure shows the seed,
/// the index and the check, and the input only with `EP9_URL_SHOW_CASES=1`).
#[test]
fn seeded_pattern_mutations() {
    let mut corpus: Vec<Vec<u8>> = EXTRA.iter().map(|s| s.to_vec()).collect();
    if let Some(dir) = wpt_dir("seeded_pattern_mutations") {
        corpus.extend(data_inputs(&dir).into_iter().map(|(_, _, input)| input));
    }
    corpus.retain(|s| !s.is_empty());
    let show = std::env::var("EP9_URL_SHOW_CASES").is_ok_and(|v| v == "1");
    let mut rng = Rng(SEED);
    let mut failures = Vec::new();
    let (mut tokenized, mut parsed) = (0usize, 0usize);
    for i in 0..INPUTS {
        let input = mutate(&mut rng, &corpus);
        let answer = rng.below(3);
        let outcome = run_checks(!show, || pattern_checks(&input, answer));
        if let Ok((strict_ok, ctor_ok)) = outcome {
            tokenized += usize::from(strict_ok);
            parsed += usize::from(ctor_ok);
        }
        if let Err(failure) = outcome {
            let mut line = format!("seed {SEED:#x} #{i}: {}", failure.check);
            if show {
                let _ = write!(
                    line,
                    "\n  input {:?} answer {answer}\n  {}",
                    input.escape_ascii().to_string(),
                    failure.detail
                );
            }
            failures.push(line);
            if failures.len() == 20 {
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Both outcomes are common: the mutations reach the error paths and the success paths.
    assert!(
        (INPUTS / 10..INPUTS * 9 / 10).contains(&tokenized) && parsed > INPUTS / 2,
        "{tokenized} {parsed}"
    );
    println!(
        "seeded_pattern_mutations: {INPUTS} inputs, {tokenized} strict tokenizes and {parsed} \
         constructor string parses succeed"
    );
}

/// The golden form of the 3 texts on the cases of the unit tests: a check of the printers.
#[test]
fn golden_text_forms() {
    assert_eq!(
        tokens_text(b"(a\xc3)", TokenPolicy::Lenient),
        "INVALID_CHAR:0\"\\xc3\" CHAR:3\")\" END:4\"\""
    );
    assert_eq!(tokens_text(b"(a\xc3)", TokenPolicy::Strict), "ERR");
    assert_eq!(
        parts_text(b"/:a\"", &Options::PATHNAME),
        "2 {SegmentWildcard None \"a\" \"/\" \"\" \"\"} {FixedText None \"\" \"\" \"\\\"\" \"\"}"
    );
    assert_eq!(parts_text(b"", &Options::DEFAULT), "0");
    assert_eq!(
        ctor_text(&run_ctor(b"#h", &BTreeMap::new(), &mut Vec::new())),
        "- - - - - - - \"h\""
    );
    assert_eq!(fnv(""), "#cbf29ce484222325");
    assert_eq!(fnv("a"), "#af63dc4c8601ec8c");
    assert_eq!(
        parse_ask("5:1 0:E 3:0"),
        Ok(BTreeMap::from([
            (0, None),
            (3, Some(false)),
            (5, Some(true))
        ]))
    );
}
