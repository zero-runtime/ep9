//! Pre-scan unit tests. Each expected value comes from the rules in the module doc:
//! estimate = sum over open frames of (1 + pending chain ops); the root frame counts 1.

use super::*;

fn est(src: &str) -> u32 {
    estimate(src.as_bytes(), false).depth
}

fn est_module(src: &str) -> u32 {
    estimate(src.as_bytes(), true).depth
}

fn regexes(src: &str) -> usize {
    literal_tokens(src.as_bytes(), false)
        .iter()
        .filter(|(k, _)| *k == LitKind::Regex)
        .count()
}

#[test]
fn empty_and_flat() {
    assert_eq!(est(""), 1);
    assert_eq!(est("a; b; c;"), 1);
}

#[test]
fn every_bracket_kind_is_a_frame() {
    assert_eq!(est("[[[0]]]"), 4);
    assert_eq!(est("((0))"), 3);
    assert_eq!(est("{ { } }"), 3);
    assert_eq!(est("f(g(h()))"), 4);
    assert_eq!(est("`${`${`${0}`}`}`"), 4);
    // Closed frames do not add up.
    assert_eq!(est("[0]; [0]; [0];"), 2);
}

#[test]
fn chain_ops_count_until_their_expression_ends() {
    assert_eq!(est("!!!x"), 4);
    assert_eq!(est("a = b = c"), 3);
    assert_eq!(est("typeof void delete x"), 4);
    assert_eq!(est("a ** b ** c"), 3);
    assert_eq!(est("x => y => z"), 3);
    // `,` and `;` end every assignment expression of the frame.
    assert_eq!(est("!a, !b, !c"), 2);
    assert_eq!(est("!a; !b; !c;"), 2);
    // Inside a frame the ops of the outer frame stay pending.
    assert_eq!(est("!(!(!x))"), 6);
}

#[test]
fn asi_resets_like_a_semicolon() {
    // A newline before a token that cannot continue the expression: ASI.
    assert_eq!(est("!a\n!b\n!c"), 2);
    // U+2028 is a line terminator too.
    assert_eq!(est("!a\u{2028}!b"), 2);
    // A binary operator continues the expression: no ASI, the op stays pending.
    assert_eq!(est("x = !a\n+ !b"), 4);
}

#[test]
fn statement_ops() {
    // At the third `(`: 3 pending `if` + the paren frame + the root.
    assert_eq!(est("if (a) if (b) if (c) x;"), 5);
    assert_eq!(est("a: b: c: x;"), 4);
    assert_eq!(est("while (a) while (b) x;"), 4);
    // A do-while tail is not a new loop: at `(a)` 2 pending `do` + the paren frame.
    assert_eq!(est("do do x; while (a); while (b);"), 4);
    assert_eq!(est("do do do x; while (a); while (b); while (c);"), 5);
    // `;` keeps an `if` pending when `else` follows: at `(b)` 2 `if` + the paren frame.
    assert_eq!(est("if (a) x; else if (b) y; else z;"), 4);
}

#[test]
fn a_statement_level_close_brace_ends_the_statement() {
    // Each `if` ends with its block, so the estimate does not grow.
    assert_eq!(est("if (a) {} if (b) {} if (c) {}"), 3);
    assert_eq!(est("function f() {} function g() {} function h() {}"), 2);
    assert_eq!(est("class A {} class B {} class C {}"), 2);
}

#[test]
fn regex_or_division_from_the_previous_token() {
    assert_eq!(regexes("a / b / c"), 0);
    assert_eq!(regexes("x = /a/g"), 1);
    assert_eq!(regexes("(x) / 2"), 0);
    assert_eq!(regexes("if (x) /a/.test(y)"), 1);
    assert_eq!(regexes("return /a/"), 1);
    assert_eq!(regexes("x = {} / 2"), 0);
    assert_eq!(regexes("{} /a/"), 1);
    assert_eq!(regexes("a++ / 2"), 0);
    assert_eq!(regexes("x = y\n/a/g.exec(z)"), 0);
    // Not a generator: `yield` is an identifier, so `/` divides.
    assert_eq!(regexes("function f() { yield / 1 / 2 }"), 0);
    assert_eq!(regexes("function* g() { yield /1/ }"), 1);
}

#[test]
fn regex_groups_and_classes_weigh_more() {
    // Root frame + 3 groups x REGEX_WEIGHT.
    assert_eq!(est("x = /(((a)))/"), 1 + 1 + 3 * REGEX_WEIGHT);
    assert_eq!(est("x = /[a]/v"), 1 + 1 + REGEX_WEIGHT);
    // A division with parentheses is not a regex.
    assert_eq!(est("x = a / ((b))"), 1 + 1 + 2);
}

#[test]
fn v_flag_classes_stay_open_after_a_nested_class() {
    // With `v`, the outer class stays open after `[a]`: 3 levels at the innermost `[a]`.
    assert_eq!(est("x = /[[a]&&[[a]&&[a]]]/v"), 1 + 1 + 3 * REGEX_WEIGHT);
    assert_eq!(est("x = /[[a]--[[a]--[a]]]/gv"), 1 + 1 + 3 * REGEX_WEIGHT);
    assert_eq!(
        est("x = /[\\q{a|bc}[\\q{d}[e]]]/v"),
        1 + 1 + 3 * REGEX_WEIGHT
    );
    assert_eq!(est("x = /[[[[a]]]]/v"), 1 + 1 + 4 * REGEX_WEIGHT);
    // Closed classes do not add up; a group holds its classes.
    assert_eq!(est("x = /[[a]][[b]]/v"), 1 + 1 + 2 * REGEX_WEIGHT);
    assert_eq!(est("x = /([[a]])([b])/v"), 1 + 1 + 3 * REGEX_WEIGHT);
    // Escaped brackets are characters.
    assert_eq!(est("x = /[\\[\\[a\\]]/v"), 1 + 1 + REGEX_WEIGHT);
    // Without `v`, classes do not nest: `[` in a class is a character, `]` outside one too.
    assert_eq!(est("x = /[[a]&&[[a]&&[a]]]/"), 1 + 1 + REGEX_WEIGHT);
    assert_eq!(est("x = /[[[[a]/u"), 1 + 1 + REGEX_WEIGHT);
    assert_eq!(est("x = /]]]((a))/"), 1 + 1 + 2 * REGEX_WEIGHT);
}

#[test]
fn keywords_in_key_position_are_names() {
    assert_eq!(est("({ if: 1, for: 2, while: 3 })"), 3);
    assert_eq!(est("a.if.for.while"), 1);
    assert_eq!(est("class A { static if() {} }"), 3);
}

#[test]
fn strings_and_comments_hide_brackets() {
    // Binary `+` is not a chain op.
    assert_eq!(est("'(((((' + \"[[[[[\""), 1);
    assert_eq!(est("// (((((\n/* [[[[[ */ x"), 1);
    assert_eq!(est("`((((( ${0} [[[[[`"), 2);
}

#[test]
fn html_comments_only_in_scripts() {
    assert_eq!(est("x = 1 <!-- (((((("), 2);
    assert!(est_module("x = 1 <!-- ((((((") > 7);
    assert_eq!(est("--> ((((((\nx"), 1);
}

#[test]
fn await_is_an_operator_only_where_it_can_be() {
    // Script, not async: an identifier.
    assert_eq!(est("await + await + x"), 1);
    // Module top level: an operator.
    assert_eq!(est_module("await await x"), 3);
    assert_eq!(est("async function f() { await await x }"), 4);
}

#[test]
fn the_position_of_the_deepest_token() {
    let e = estimate(b"a;\n[[[0]]]", false);
    assert_eq!(e.depth, 4);
    // First reached at the third `[`.
    assert_eq!(e.at, 5);
}

/// The texts of one corpus file for [`corpus_estimates`]: the whole text, then 2 parts of it. A
/// part starts or ends at any character, so the scanner also sees unmatched closers, open frames
/// at the end, and literals and comments that are cut.
fn texts_of(src: &str) -> [&str; 3] {
    let cut = |mut at: usize| {
        while !src.is_char_boundary(at) {
            at += 1;
        }
        at
    };
    [
        src,
        &src[cut(src.len() / 3)..],
        &src[..cut(src.len() / 3 * 2)],
    ]
}

/// SHA-256 over the estimates (depth, at) of every corpus file in the order of `files`: the 3
/// [`texts_of`] the file, each for both goals. Also the number of estimates.
fn corpus_estimates(files: &[&std::path::Path]) -> (String, usize) {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let rows = Mutex::new(vec![[Estimate { depth: 0, at: 0 }; 6]; files.len()]);
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(12);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let src = std::fs::read_to_string(path)
                        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    let mut row = [Estimate { depth: 0, at: 0 }; 6];
                    for (k, text) in texts_of(&src).into_iter().enumerate() {
                        row[2 * k] = estimate(text.as_bytes(), false);
                        row[2 * k + 1] = estimate(text.as_bytes(), true);
                    }
                    rows.lock().unwrap()[i] = row;
                }
            });
        }
    });
    let rows = rows.into_inner().unwrap();
    let mut h = ep9_bytecode::sha256::Sha256::default();
    for e in rows.iter().flatten() {
        h.update(&e.depth.to_le_bytes());
        h.update(&e.at.to_le_bytes());
    }
    let digest = ep9_bytecode::sha256::to_hex(&h.finish());
    (digest, rows.len() * 6)
}

/// [`corpus_estimates`] of the corpus, measured with the scanner before W4 of A2 PREPARSE (debug
/// and release, linux-arm64). It changes only with a rule of the estimate or with the corpus.
const CORPUS_ESTIMATES: &str = "7069d801d84cac3e225fd5306a338eaa39152f8dd06e6a102d61c391978468a9";

/// No estimate of the corpus moves when the scanner gets faster (also a part of the corpus run,
/// `bytecodegen/corpus.rs`).
#[test]
#[ignore = "corpus check; needs third_party checkouts; run on demand"]
fn corpus_estimates_do_not_change() {
    let files = crate::bytecodegen::corpus::corpus_files();
    check_corpus(
        &files
            .iter()
            .map(|(p, _, _)| p.as_path())
            .collect::<Vec<_>>(),
    );
}

pub(crate) fn check_corpus(files: &[&std::path::Path]) {
    let (digest, n) = corpus_estimates(files);
    println!("PRESCAN-CORPUS {digest} over {n} estimates");
    assert_eq!(digest, CORPUS_ESTIMATES, "an estimate changed");
}

/// The filter in front of the keyword match lets every keyword through, and no other word is one.
#[test]
fn the_keyword_filter_passes_every_keyword() {
    for word in KEYWORDS {
        assert_ne!(keyword(word), Kw::None, "{word:?}");
        assert_eq!(keyword(word), keyword_of(word), "{word:?}");
        let longer = [word, &b"x"[..]].concat();
        for other in [&word[1..], &word[..word.len() - 1], &longer] {
            assert_eq!(keyword(other), keyword_of(other), "{other:?}");
        }
    }
    for word in [
        "",
        "$",
        "_",
        "\u{e9}",
        "IF",
        "Function",
        "instanceofinstanceof",
    ] {
        assert_eq!(keyword(word.as_bytes()), Kw::None, "{word}");
    }
}
