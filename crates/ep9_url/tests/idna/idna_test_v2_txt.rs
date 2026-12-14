// ep9 code, not ported from ada-url (R38 section 9.2: oracle 2, the IdnaTestV2.txt run).

//! L1: `IdnaTestV2.txt` at Unicode 17.0.0, the Unicode test file (oracle 2 of R38 section 9.2).
//! The WPT `IdnaTestV2.json` was made without the Bidi lines (0 of its cases have a B1-B6
//! status), so this file is the reject-side data of CheckBidi (the v4.1.1 fix) and more
//! ContextJ data. The file comes from `data/fetch-ucd.sh` (sha256-pinned) into the folder of
//! `EP9_URL_UCD_DIR`.
//!
//! ```text
//!  per data line: source; toUnicode; toUnicodeStatus; toAsciiN; toAsciiNStatus; (T columns)
//!   blank toUnicode = source; blank toUnicodeStatus = []; blank toAsciiN = toUnicode;
//!   blank toAsciiNStatus = toUnicodeStatus; "" = the empty string; \uXXXX and \x{X} escapes
//!   the flags of the URL Standard: the status codes V2, V3 (CheckHyphens), U1
//!   (UseSTD3ASCIIRules), A4_1, A4_2 (VerifyDnsLength) are ignored
//!  to_ascii      a non-ASCII source (ada only lowercases an ASCII one: ada_idna.cpp:6563-6566)
//!                no status left -> idna::to_ascii(source) = toAsciiN; else it fails
//!  to_unicode    no status left in toUnicodeStatus and toAsciiNStatus (any source)
//!                -> idna::to_unicode(toAsciiN) = toUnicode
//!  to_unicode    an ASCII source as it is -> idna::to_unicode(source) = ada's answer (below),
//!  (source)      where the file gives it
//! ```
//!
//! **ToUnicode on the source: ada's answer, not UTS 46 where they differ.** ada's `to_unicode`
//! (`ada_idna.cpp:6815-6922`) maps nothing and never fails: an ACE label that fails a step (the
//! decode, map, NFC, check_label: the combining mark, ContextJ, CheckBidi) stays as it is, and
//! the whole input stays as it is when an ASCII label breaks RFC 5893 only because the domain is
//! a Bidi domain. UTS 46 maps the input first (upper case to lower case) and gives the decoded
//! label with an error. So for an ASCII source:
//!
//! ```text
//!  no status left in toUnicodeStatus  each label: a label with an upper-case letter as it is (in
//!                                     the prefix it is not "xn--"; in the Punycode digits the
//!                                     decode fails; in the basic part map changes the decode),
//!                                     else the label of toUnicode
//!  a status left, 1 label             the source as it is
//!  a status left, 2 or more labels    not given by the file (one status for the domain, not one
//!                                     per label): A_LABELS has such domains
//! ```
//!
//! [`A_LABELS`] lists direct A-label inputs of the file where ada and UTS 46 differ: NFC (V1),
//! ContextJ (C1, C2), a leading combining mark (V6), CheckBidi per label and for the whole input,
//! and an upper-case letter in an A-label. Those answers and the rule above were checked once
//! against ada C++ v4.1.1 (its `to_unicode`, `src/ada_idna.cpp` built alone): the same answer on
//! each line.
//!
//! A source is read as UTF-16 units and goes through `transcode::utf16_to_utf8_lossy`, as the
//! JSON cases do (an escaped lone surrogate becomes U+FFFD). The done line is 0 unexplained
//! misses: a miss where the port does what ada v4.1.1 does stays (the goal is a port of ada);
//! it is listed in `EXPLAINED` with the ada code path, and the test fails on any other miss
//! and on a listed line that no longer misses.

use super::{data_file, required, utf8};
use crate::idna;

/// The status codes that the flags of the URL Standard ignore (`IdnaTestV2.txt:79-86`).
const IGNORED: [&str; 5] = ["V2", "V3", "U1", "A4_1", "A4_2"];

/// The data lines of the 17.0.0 file, and those with a non-ASCII source.
const DATA_LINES: usize = 6391;
const NON_ASCII_SOURCES: usize = 4043;

/// The ASCII sources whose ToUnicode answer the file gives (module docs), and those of them
/// where ada's answer is not the toUnicode column.
const SOURCES_GIVEN: usize = 238;
const SOURCES_ADA_DIFFERS: usize = 37;

/// Direct A-label inputs of the 17.0.0 file where ada's ToUnicode is not UTS 46's: (the line,
/// the source, ada v4.1.1's answer, the toUnicode column). ada keeps a label that fails a step,
/// or the whole input for an ASCII label that breaks RFC 5893 in a Bidi domain; UTS 46 gives
/// the decoded labels and an error.
const A_LABELS: &[(usize, &str, &str, &str)] = &[
    // [B5, B6]: CheckBidi.
    (117, "xn--0ca24w", "xn--0ca24w", "\u{E0}\u{5D0}"),
    // [B1]: CheckBidi; the other label decodes.
    (
        122,
        "xn--0-sfa.xn--4db",
        "xn--0-sfa.\u{5D0}",
        "0\u{E0}.\u{5D0}",
    ),
    // [B1, V6]: a leading combining mark.
    (134, "xn--ssa.xn--4db", "xn--ssa.\u{5D0}", "\u{308}.\u{5D0}"),
    // [C1], [C2]: ContextJ.
    (157, "xn--ab-j1t", "xn--ab-j1t", "a\u{200C}b"),
    (182, "xn--ab-m1t", "xn--ab-m1t", "a\u{200D}b"),
    // [V1]: the decode is not NFC.
    (295, "xn--u-ccb", "xn--u-ccb", "u\u{308}"),
    // [V6]: a leading combining mark, in the third of 4 labels.
    (448, "a.b.xn--c-bcb.d", "a.b.xn--c-bcb.d", "a.b.\u{308}c.d"),
    // [B1]: the ASCII label "0a" breaks RFC 5893 in a Bidi domain: the whole input.
    (453, "0a.xn--4db", "0a.xn--4db", "0a.\u{5D0}"),
    // [B1]: CheckBidi of the second label; the others as they are or decoded.
    (
        454,
        "c.xn--0-eha.xn--4db",
        "c.xn--0-eha.\u{5D0}",
        "c.0\u{FC}.\u{5D0}",
    ),
    // [B6, V3]: the ASCII label "b-" breaks RFC 5893 in a Bidi domain: the whole input.
    (457, "b-.xn--4db", "b-.xn--4db", "b-.\u{5D0}"),
    // No status: the decode "A" U+00F6 is not what map gives ("a" U+00F6), so ada keeps it.
    (561, "xn--A-1ga", "xn--A-1ga", "a\u{F6}"),
];

/// The misses where the port does what ada v4.1.1 does: (the check, the line number, why).
const EXPLAINED: &[(&str, usize, &str)] = &[];

/// One data line.
struct Line {
    number: usize,
    source: Vec<u16>,
    to_unicode: Vec<u16>,
    to_unicode_status: Vec<String>,
    to_ascii_n: Vec<u16>,
    to_ascii_n_status: Vec<String>,
}

/// A column with its escapes (`\uXXXX`, `\x{X}`) undone, as UTF-16 units; `""` is the empty
/// string.
fn unescape(column: &str, number: usize) -> Vec<u16> {
    if column == "\"\"" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut rest = column;
    while let Some(c) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix("\\u") {
            let hex = tail
                .get(..4)
                .unwrap_or_else(|| panic!("line {number}: \\u"));
            out.push(u16::from_str_radix(hex, 16).unwrap_or_else(|_| panic!("line {number}")));
            rest = &tail[4..];
        } else if let Some(tail) = rest.strip_prefix("\\x{") {
            let end = tail
                .find('}')
                .unwrap_or_else(|| panic!("line {number}: \\x{{"));
            let cp =
                u32::from_str_radix(&tail[..end], 16).unwrap_or_else(|_| panic!("line {number}"));
            match char::from_u32(cp) {
                Some(ch) => out.extend(ch.encode_utf16(&mut [0; 2]).iter()),
                // A surrogate code point: one unit.
                None => out.push(u16::try_from(cp).unwrap_or_else(|_| panic!("line {number}"))),
            }
            rest = &tail[end + 1..];
        } else {
            out.extend(c.encode_utf16(&mut [0; 2]).iter());
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// A status column: `[A, B]` as its codes; blank is `None` (the caller takes the default).
fn status(column: &str, number: usize) -> Option<Vec<String>> {
    if column.is_empty() {
        return None;
    }
    let inner = column
        .strip_prefix('[')
        .and_then(|c| c.strip_suffix(']'))
        .unwrap_or_else(|| panic!("line {number}: a status that is not [..]: {column:?}"));
    Some(
        inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// The data lines of the file, and its version line.
fn read(text: &str) -> (String, Vec<Line>) {
    let mut version = String::new();
    let mut lines = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let number = i + 1;
        if let Some(v) = raw.strip_prefix("# Version: ") {
            version = v.trim().to_string();
        }
        let data = raw.split('#').next().unwrap_or_default();
        if data.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = data
            .split(';')
            .map(|c| c.trim_matches([' ', '\t']))
            .collect();
        assert!(cols.len() >= 7, "line {number}: {} columns", cols.len());
        let source = unescape(cols[0], number);
        let to_unicode = if cols[1].is_empty() {
            source.clone()
        } else {
            unescape(cols[1], number)
        };
        let to_unicode_status = status(cols[2], number).unwrap_or_default();
        let to_ascii_n = if cols[3].is_empty() {
            to_unicode.clone()
        } else {
            unescape(cols[3], number)
        };
        let to_ascii_n_status =
            status(cols[4], number).unwrap_or_else(|| to_unicode_status.clone());
        lines.push(Line {
            number,
            source,
            to_unicode,
            to_unicode_status,
            to_ascii_n,
            to_ascii_n_status,
        });
    }
    (version, lines)
}

/// The codes the URL Standard's flags keep.
fn kept(codes: &[String]) -> Vec<&str> {
    codes
        .iter()
        .map(String::as_str)
        .filter(|c| !IGNORED.contains(c))
        .collect()
}

/// ada's ToUnicode answer for the ASCII source `source` of `line`, where the file gives it
/// (module docs); `None` for a domain of 2 or more labels with a status left.
fn ada_to_unicode(line: &Line, source: &str) -> Option<String> {
    if !kept(&line.to_unicode_status).is_empty() {
        return (!source.contains('.')).then(|| source.to_owned());
    }
    let to_unicode = String::from_utf16_lossy(&line.to_unicode);
    let decoded: Vec<&str> = to_unicode.split('.').collect();
    let labels: Vec<&str> = source.split('.').collect();
    assert_eq!(
        labels.len(),
        decoded.len(),
        "line {}: the labels of the source and of toUnicode",
        line.number
    );
    let answer: Vec<&str> = labels
        .iter()
        .zip(&decoded)
        .map(|(&label, &decoded)| {
            if label.bytes().any(|b| b.is_ascii_uppercase()) {
                label
            } else {
                decoded
            }
        })
        .collect();
    Some(answer.join("."))
}

#[test]
fn idna_test_v2_txt() {
    let dir = std::env::var_os("EP9_URL_UCD_DIR");
    let path = dir.map(|d| std::path::PathBuf::from(d).join("IdnaTestV2.txt"));
    let how = "set EP9_URL_UCD_DIR to a folder that crates/ep9_url/data/fetch-ucd.sh filled";
    let text = match &path {
        Some(p) => data_file("idna_test_v2_txt", p, required(), how),
        None => {
            assert!(
                !required(),
                "idna_test_v2_txt: EP9_URL_REQUIRE_ADA=1 and no EP9_URL_UCD_DIR ({how})"
            );
            println!("idna_test_v2_txt: skipped (no EP9_URL_UCD_DIR; {how})");
            None
        }
    };
    let Some(text) = text else {
        return;
    };
    let text = String::from_utf8(text).expect("IdnaTestV2.txt is UTF-8");
    let (version, lines) = read(&text);
    let (major, minor, update) = idna::UNICODE_VERSION;
    assert_eq!(
        version,
        format!("{major}.{minor}.{update}"),
        "the file's version line"
    );
    assert_eq!(lines.len(), DATA_LINES, "the data lines of the 17.0.0 file");

    // The rows of A_LABELS are lines of this file, and the rule gives their answer where the
    // file gives it.
    for &(number, input, ada, uts46) in A_LABELS {
        let line = lines
            .iter()
            .find(|l| l.number == number)
            .unwrap_or_else(|| panic!("A_LABELS: no data line {number}"));
        assert_eq!(
            (
                String::from_utf16_lossy(&line.source),
                String::from_utf16_lossy(&line.to_unicode)
            ),
            (input.to_owned(), uts46.to_owned()),
            "A_LABELS line {number}: the source and the toUnicode column"
        );
        if let Some(answer) = ada_to_unicode(line, input) {
            assert_eq!(answer, ada, "A_LABELS line {number}: the rule's answer");
        }
    }

    let mut misses: Vec<(&str, usize, String)> = Vec::new();
    let (mut ascii_sources, mut a_ok, mut a_err, mut u_checked) = (0, 0, 0, 0);
    let (mut s_given, mut s_differs) = (0, 0);
    for line in &lines {
        let source = utf8(&line.source);
        let to_ascii_status = kept(&line.to_ascii_n_status);
        if source.is_ascii() {
            ascii_sources += 1;
            let source = String::from_utf8_lossy(&source);
            if let Some(expected) = ada_to_unicode(line, &source) {
                s_given += 1;
                s_differs += usize::from(expected != String::from_utf16_lossy(&line.to_unicode));
                let given = idna::to_unicode(&source);
                if given != expected {
                    misses.push((
                        "to_unicode(source)",
                        line.number,
                        format!("source {source:?}: expected {expected:?}, got {given:?}"),
                    ));
                }
            }
        } else {
            let expected = to_ascii_status
                .is_empty()
                .then(|| String::from_utf16_lossy(&line.to_ascii_n));
            match expected {
                Some(_) => a_ok += 1,
                None => a_err += 1,
            }
            let given = idna::to_ascii(&source).ok();
            if given != expected {
                misses.push((
                    "to_ascii",
                    line.number,
                    format!(
                        "source {:?}: expected {:?} (status {:?}), got {:?}",
                        String::from_utf8_lossy(&source),
                        expected,
                        line.to_ascii_n_status,
                        given
                    ),
                ));
            }
        }
        if to_ascii_status.is_empty() && kept(&line.to_unicode_status).is_empty() {
            u_checked += 1;
            let input = String::from_utf16_lossy(&line.to_ascii_n);
            let expected = String::from_utf16_lossy(&line.to_unicode);
            let given = idna::to_unicode(&input);
            if given != expected {
                misses.push((
                    "to_unicode",
                    line.number,
                    format!("input {input:?}: expected {expected:?}, got {given:?}"),
                ));
            }
        }
    }
    let unexplained: Vec<String> = misses
        .iter()
        .filter(|(check, number, _)| !EXPLAINED.iter().any(|(c, n, _)| c == check && n == number))
        .map(|(check, number, what)| format!("{check} line {number}: {what}"))
        .collect();
    let stale: Vec<String> = EXPLAINED
        .iter()
        .filter(|(c, n, _)| {
            !misses
                .iter()
                .any(|(check, number, _)| check == c && number == n)
        })
        .map(|(c, n, why)| format!("{c} line {n} ({why})"))
        .collect();
    println!(
        "idna_test_v2_txt: {} data lines, version {version}; to_ascii: {} non-ASCII sources \
         ({a_ok} expect an ASCII domain, {a_err} expect a failure), {ascii_sources} ASCII sources \
         skipped; to_unicode: {u_checked} lines checked; to_unicode(source): {s_given} ASCII \
         sources whose answer the file gives ({s_differs} where ada's answer is not the \
         toUnicode column), {} not given; {} misses, {} explained, {} unexplained",
        lines.len(),
        lines.len() - ascii_sources,
        ascii_sources - s_given,
        misses.len(),
        misses.len() - unexplained.len(),
        unexplained.len(),
    );
    for (check, number, why) in EXPLAINED {
        println!("idna_test_v2_txt: explained miss: {check} line {number}: {why}");
    }
    assert_eq!(lines.len() - ascii_sources, NON_ASCII_SOURCES);
    assert_eq!(
        (s_given, s_differs),
        (SOURCES_GIVEN, SOURCES_ADA_DIFFERS),
        "the ASCII sources whose answer the file gives"
    );
    assert!(
        unexplained.is_empty() && stale.is_empty(),
        "{} unexplained misses:\n{}\n{} listed lines that no longer miss:\n{}",
        unexplained.len(),
        unexplained.join("\n"),
        stale.len(),
        stale.join("\n")
    );
}

/// The rows of [`A_LABELS`]: ada's answer, which is not UTS 46's (no data file needed).
#[test]
fn to_unicode_a_labels() {
    for &(number, input, ada, uts46) in A_LABELS {
        assert_ne!(ada, uts46, "A_LABELS line {number}: ada and UTS 46 differ");
        assert_eq!(
            idna::to_unicode(input),
            ada,
            "A_LABELS line {number}: {input:?}"
        );
    }
}

#[test]
fn reader_forms() {
    assert_eq!(unescape("\"\"", 1), Vec::<u16>::new());
    assert_eq!(
        unescape("a\\u05D0\\x{1F600}\\x{D800}", 1),
        [0x61, 0x5D0, 0xD83D, 0xDE00, 0xD800]
    );
    assert_eq!(status("", 1), None);
    assert_eq!(status("[]", 1), Some(Vec::new()));
    assert_eq!(
        status("[B5, B6]", 1),
        Some(vec!["B5".to_string(), "B6".to_string()])
    );
    let (version, lines) = read(
        "# Version: 17.0.0\n\
         fa\u{DF}.de; ; ; xn--fa-hia.de; ; fass.de;  # x\n\
         \n\
         0\u{E0}.\\u05D0; ; [B1]; xn--0-sfa.xn--4db; ; ;  # y\n\
         a.b; ; [V3]; ; [A4_2]; ; # z\n",
    );
    assert_eq!(version, "17.0.0");
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].number, 2);
    assert_eq!(lines[0].to_unicode, lines[0].source);
    assert_eq!(
        String::from_utf16_lossy(&lines[0].to_ascii_n),
        "xn--fa-hia.de"
    );
    assert!(lines[0].to_ascii_n_status.is_empty());
    assert_eq!(lines[1].to_ascii_n_status, ["B1"]);
    assert_eq!(lines[2].to_unicode_status, ["V3"]);
    assert_eq!(lines[2].to_ascii_n_status, ["A4_2"]);
    assert_eq!(lines[2].to_ascii_n, lines[2].source);
    assert!(kept(&lines[2].to_ascii_n_status).is_empty());
}
