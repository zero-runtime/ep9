//! The scanner of names against node, and its time on hostile texts.

use std::time::{Duration, Instant};

use super::{Names, scan};

/// `tests/data/names.txt`: texts and the names that node 24.22.1 gives for each one.
const FORMS: &str = include_str!("../../tests/data/names.txt");

/// Each text of the file gives node's names, also with CRLF line ends.
#[test]
fn the_forms_give_the_names_of_node() {
    let mut n = 0;
    for part in FORMS.split("\n=== ").skip(1) {
        let (title, rest) = part.split_once('\n').expect("a title");
        let (text, answer) = rest.rsplit_once("\n--> ").expect("an answer");
        let (names, from) = answer.trim_end().split_once(" from").expect("two lists");
        let list = |s: &str| -> Vec<String> {
            s.split_whitespace()
                .map(|w| w.replace("(space)", " ").replace("(empty)", ""))
                .collect()
        };
        let want = Names {
            exports: list(names),
            reexports: list(from),
        };
        assert_eq!(scan(text), want, "{title}");
        assert_eq!(scan(&text.replace('\n', "\r\n")), want, "{title} with CRLF");
        n += 1;
    }
    assert!(n >= 60, "{n} forms");
}

/// Names that no list of the file can show. node's scanner takes U+2028 for a character of a name.
#[test]
fn a_name_with_a_line_end() {
    assert_eq!(scan("exports['a\\n\\t'] = 1;").exports, ["a\n\t"]);
    let text = "exports\u{2028}.a = 1; exports.\u{2029}b = 2; exports['c\u{2028}d'] = 3;\n\
                module.exports = {\u{2028} x, y\u{2029} };";
    let want = ["\u{2029}b", "c\u{2028}d", "\u{2028}"];
    assert_eq!(scan(text).exports, want);
}

/// A text that is cut at any byte, also in the middle of a form or of a character, is no panic.
#[test]
fn a_cut_text_is_no_panic() {
    for part in FORMS.split("\n=== ").skip(1) {
        for i in 0..=part.len() {
            let (front, back) = part.as_bytes().split_at(i);
            scan(&String::from_utf8_lossy(front));
            scan(&String::from_utf8_lossy(back));
        }
    }
}

/// The time is linear in the text: 10 MB of each hostile form ends in the time limit. A quadratic
/// scan of one of them takes hours. (Measured in a release build: 5 to 112 ms for each.)
#[test]
fn hostile_texts_take_linear_time() {
    const SIZE: usize = 10_000_000;
    let fill = |piece: &str| piece.repeat(SIZE / piece.len());
    let texts = [
        ("brackets that open", fill("(")),
        ("brackets that open and close", fill("({[]})")),
        ("templates in templates", fill("`${")),
        ("a template in a template, closed", fill("`${`${1}`}`;")),
        (
            "a RegExp that looks like a comment",
            fill("a = /[/*]/ + b / c /*/ */;\n"),
        ),
        ("a RegExp that does not end", fill("/a")),
        (
            "a division or a RegExp behind a bracket",
            fill("if (a) /b/.c(); d[0] / e;"),
        ),
        ("comments", fill("/* * /*/")),
        ("a comment that does not end", fill("/*")),
        ("exports with no name", fill("exports.")),
        ("exports behind comments", fill("exports/**/./**/")),
        ("exports in brackets", fill("exports[")),
        (
            "one long list",
            format!("module.exports = {{{}}}", fill("a, ")),
        ),
        ("lists that do not end", fill("module.exports = {a, ")),
        ("requires", fill("var a = require('b');")),
        ("requires that do not end", fill("require(")),
        (
            "defines",
            fill("Object.defineProperty(exports, 'a', { enumerable: true, get: function () {"),
        ),
        (
            "keys",
            fill("Object.keys(a).forEach(function (k) { if (k === "),
        ),
        (
            "names",
            (0..SIZE / 16)
                .map(|i| format!("exports.a{i}=1;\n"))
                .collect(),
        ),
        (
            "names given on",
            (0..SIZE / 32)
                .map(|i| format!("__export(require('{i}'));\n"))
                .collect(),
        ),
        ("escapes", format!("exports['{}'] = 1", fill("\\u{61}"))),
        ("blanks", fill(" \n\t")),
        ("no ASCII", fill("\u{1F600}\u{2028}")),
        ("classes", fill("class a extends b { c = /d/ } ")),
    ];
    let limit = Duration::from_secs(20);
    for (title, text) in &texts {
        let t0 = Instant::now();
        scan(text);
        let took = t0.elapsed();
        assert!(took < limit, "{title}: {took:?}");
    }
}
