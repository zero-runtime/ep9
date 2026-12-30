//! The regex literal check: each regex literal is parsed once, after the oxc parse.
//!
//! ```text
//! oxc_parser: parse_regular_expression off, tokens on --> AST, tokens, diagnostics
//!   (debug builds: only when a first parse with tokens off has no fatal error; see `parse`)
//!   v
//! check: for each RegExp token of the final token list
//!   oxc_regular_expression::LiteralParser (the same pattern text, flags text and span
//!   offsets as oxc_parser 0.165 parse_literal_regexp) --> an error goes into diagnostics
//!   v
//! the callers read the diagnostics as before (lib.rs parse, eval.rs on_worker)
//! ```
//!
//! Why (fuzz triage of the eval_context timeout bb32e719, Fix 1): with
//! `parse_regular_expression` on, oxc_parser parses the pattern each time that it parses the
//! literal. It parses the text in a failed arrow head (`(a=` ...) again (0.158: only if it cannot
//! reuse the head), so a literal in d heads is parsed d+1 times. The duplicate group name check of
//! oxc_regular_expression 0.157 was quadratic in the groups of one name (0.158 is linear), so
//! the time grew with d x g^2. Here the pattern is parsed once for each literal.
//!
//! Why the token list and not an AST walk:
//! - A parser rewind (arrow head, lookahead) cuts the token list where it cuts the parser
//!   errors. So the final list has one RegExp token for each literal of the last parse pass,
//!   and the set of regex errors is the same as with `parse_regular_expression` on.
//! - It is a flat loop. An AST walk must stop at the depth cap (a member chain `/(/.a.a...`
//!   deeper than `AST_CAP`), and then a regex error below the cap is a RangeError, not a
//!   SyntaxError.
//! - The regex parser recurses (`prescan::REGEX_WEIGHT`). Here it runs near the base of the
//!   worker stack, not at the parser's depth, so the stack budget of `stack.rs` still holds.
//!   It has no stack check of its own (layer 1 patches only oxc_parser): before each literal,
//!   its group and class nesting at `stack::REGEX_PER_GROUP` with the margin must fit the stack
//!   above the limit, else the parse gives RangeError(StackLimit) (l1.rs).
//!
//! Once for each text (`Literals::Checked`): the recognizer (`recognize`) runs the same check on
//! each literal of an eval text that it takes, so the parse of its skeleton does not run it
//! again. No function of a lazy unit compiles from a text that was not checked, so neither the
//! recognizer nor the parse of its first call (`one.rs`) does. Debug builds check again.
//!
//! A literal with only the common forms does not need the parser there: [`plain_nesting`] reads it
//! in one loop. Each other one, and each one with an error, goes to the parser.
//!
//! A text of [`LISTED`] bytes or more has no token list: its literals come from an AST walk
//! ([`crate::depth::regex_literals`]).
//!
//! Limits (the result is a SyntaxError in each case, as before):
//! - After a fatal parse error, oxc gives an empty token list (and an empty AST). Then only
//!   the parser errors are reported. Before, the regex errors in front of the fatal error
//!   were reported too.
//! - The regex errors come after all oxc_parser errors. So the first error (the thrown
//!   message) can change: for `x = /a/uv;` it is now the parser's `u` and `v` flags error.
//! - oxc_parser adds "Flow is not supported" (a first comment with `@flow`) only when it
//!   found an error itself. A regex error does not count now. So `/* @flow */ /(/;` gives the
//!   regex error and not the Flow error.

use oxc_allocator::Allocator;
#[cfg(debug_assertions)]
use oxc_diagnostics::Diagnostics;
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, ParseOptions, Parser, ParserReturn, Token};
use oxc_regular_expression::{LiteralParser, Options};
use oxc_span::{SourceType, Span};

use crate::l1::L1Config;
use crate::{CompileError, RangeError};

/// What is known of the regex literals of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Literals {
    Unknown,
    /// The check took each one, in this text or in the one that it is a part of.
    Checked,
}

/// The length of a text from which on oxc has no room for its token list: the list gets 16 bytes for each
/// byte of the text and for the end, and an oxc vector of more than `u32::MAX` bytes is a panic.
const LISTED: usize = u32::MAX as usize / size_of::<Token>();

/// Why [`parse`] gave no parse result.
#[derive(Debug)]
pub(crate) enum Stopped {
    /// Debug pass 1 had a fatal error: its diagnostics.
    #[cfg(debug_assertions)]
    Fatal(Diagnostics),
    /// Layer 1 (l1.rs): the stack check stopped the parse (`ParserReturn::stack_limit_hit`).
    /// The byte offset of the stop, if oxc gave one.
    StackLimit(Option<u32>),
}

impl Stopped {
    /// The error of the front end: a SyntaxError (pass 1) or RangeError(StackLimit).
    pub(crate) fn into_error(self, source: &str) -> CompileError {
        match self {
            #[cfg(debug_assertions)]
            Self::Fatal(diagnostics) => crate::early_errors(source, diagnostics.errors()).into(),
            Self::StackLimit(at) => RangeError::stack_limit(source, at).into(),
        }
    }
}

/// Layer 1: the stop of a parse, read from the flag (never from the message, and never from
/// `fatal_error` alone: oxc keeps `fatal_error` and drops the message when the lexer has an
/// error at the end of the text).
fn stack_stop(parsed: &ParserReturn<'_>) -> Option<Stopped> {
    parsed.stack_limit_hit.then(|| {
        let at = parsed
            .diagnostics
            .errors()
            .next()
            .and_then(|d| d.labels.first().map(|l| l.offset()));
        Stopped::StackLimit(at)
    })
}

/// The oxc parse of the front end (lib.rs `parse`, eval.rs `on_worker`): regex parsing off,
/// tokens on, then [`check`] on the final token list. The parser config is [`L1Config`] (layer
/// 1: a stack check at each recursion entry, with this thread's limit).
///
/// ```text
/// debug assertions on (tests, fuzz builds, a debug CLI):
///   pass 1: oxc_parser, tokens off, own arena --stack stop--> Err(StackLimit)
///                                             --fatal error--> Err(Fatal(its diagnostics))
///     v no fatal error
///   pass 2: oxc_parser, tokens on --stack stop--> Err(StackLimit)
///     --> check(tokens) --> Ok(parsed)
/// release: pass 2 only --> Ok(parsed) (the caller reads `fatal_error`)
/// ```
///
/// Why pass 1 (fuzz.yml run 41579263254, frontend_compile; decision M6-ORCH-23): after a
/// fatal error, oxc_parser 0.165 keeps the current token but moves the lexer to the end of
/// the text. If that token is `/` or `/=` and the parser then parses an expression
/// (`export default@import/f`), `Lexer::next_regex` takes the end of the text as the token
/// start. With tokens on, a `debug_assert!` of the oxc lexer (lexer/mod.rs:515) then fails.
/// With tokens off nothing fails. A fatal error makes oxc drop the tokens anyway, so pass 1
/// gives the diagnostics of a tokens-on parse. The tokens setting only adds the token list,
/// so pass 2 takes the path of pass 1: no fatal error, and the lexer never jumps ahead.
///
/// The assert exists only with debug assertions, so release keeps one parse (pass 1 costs
/// about +11% parse time). Remove pass 1 when an oxc release has the fix.
///
/// # Errors
///
/// [`Stopped::StackLimit`] when the stack check of layer 1 stopped a pass. Debug assertions on:
/// [`Stopped::Fatal`] with the diagnostics of a pass 1 with a fatal error.
pub(crate) fn parse<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    source_type: SourceType,
) -> Result<ParserReturn<'a>, Stopped> {
    parse_with(allocator, source, source_type, Literals::Unknown)
}

/// [`parse`], with no [`check`] of literals that are [`Literals::Checked`]. Then nothing reads the
/// token list, so the parse makes none ([`ParserReturn::tokens`] is empty): oxc reserves 16 bytes
/// for each byte of the text for it. Debug builds make it in a parse of their own, and check it.
///
/// # Errors
///
/// As [`parse`].
pub(crate) fn parse_with<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    source_type: SourceType,
    literals: Literals,
) -> Result<ParserReturn<'a>, Stopped> {
    parse_listed(allocator, source, source_type, literals, is_listed(source))
}

/// [`parse_with`]. `listed`: the parse can have a token list.
fn parse_listed<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    source_type: SourceType,
    literals: Literals,
    listed: bool,
) -> Result<ParserReturn<'a>, Stopped> {
    // Regex literals: oxc_parser keeps the pattern text; `check` parses each one once (with
    // this option on, oxc parses a pattern again on each rescan of its text).
    let options = ParseOptions {
        parse_regular_expression: false,
        ..ParseOptions::default()
    };
    #[cfg(debug_assertions)]
    {
        let scratch = crate::buffers::arena(source.len());
        let first = Parser::new(&scratch, source, source_type)
            .with_options(options)
            .with_config(L1Config::for_this_thread(false))
            .parse();
        if let Some(stop) = stack_stop(&first) {
            return Err(stop);
        }
        if first.fatal_error {
            return Err(Stopped::Fatal(first.diagnostics));
        }
    }
    let mut parsed = Parser::new(allocator, source, source_type)
        .with_options(options)
        .with_config(L1Config::for_this_thread(
            literals == Literals::Unknown && listed,
        ))
        .parse();
    if let Some(stop) = stack_stop(&parsed) {
        return Err(stop);
    }
    if literals == Literals::Unknown {
        let checked = if listed {
            check(source, &parsed.tokens, &mut parsed.diagnostics)
        } else {
            let found = crate::depth::regex_literals(&parsed.program);
            check_each(source, found, &mut parsed.diagnostics)
        };
        checked.map_err(|at| Stopped::StackLimit(Some(at)))?;
    } else {
        #[cfg(debug_assertions)]
        if listed {
            check_again(source, source_type, options);
        }
    }
    Ok(parsed)
}

/// Does a parse of `source` with [`Literals::Unknown`] give its token list?
pub(crate) fn is_listed(source: &str) -> bool {
    source.len() < LISTED
}

/// Where the regex literals of `parsed`, a parse of `source` with [`Literals::Unknown`], are.
pub(crate) fn literals_of(source: &str, parsed: &ParserReturn<'_>) -> Vec<(u32, u32)> {
    if is_listed(source) {
        listed_literals(&parsed.tokens).collect()
    } else {
        crate::depth::regex_literals(&parsed.program)
    }
}

/// The start and the end of each RegExp token of `tokens`.
fn listed_literals(tokens: &[Token]) -> impl Iterator<Item = (u32, u32)> {
    let literals = tokens.iter().filter(|t| t.kind() == Kind::RegExp);
    literals.map(|t| (t.start(), t.end()))
}

/// Debug builds: no literal of `source`, whose literals are [`Literals::Checked`], has an error.
#[cfg(debug_assertions)]
fn check_again(source: &str, source_type: SourceType, options: ParseOptions) {
    let scratch = crate::buffers::arena(source.len());
    let parsed = Parser::new(&scratch, source, source_type)
        .with_options(options)
        .with_config(L1Config::for_this_thread(true))
        .parse();
    // A literal that does not fit this stack ends the check: no error of the text.
    let mut errors = Vec::new();
    let _ = check(source, &parsed.tokens, &mut errors);
    debug_assert!(errors.is_empty(), "a checked literal: {errors:?}");
}

#[cfg(test)]
thread_local! {
    /// Test only: the number of `LiteralParser` runs on this thread.
    static LITERAL_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test only: the number of `LiteralParser` runs on this thread so far.
#[cfg(test)]
pub(crate) fn literal_parses() -> usize {
    LITERAL_PARSES.with(std::cell::Cell::get)
}

/// Parse the pattern and flags of each RegExp token in `tokens` once, and push each error
/// into `diagnostics`.
///
/// `tokens` must be the final token list of an oxc parse of `source` (a tokens-on config).
///
/// # Errors
///
/// Layer 1: the start of the first literal whose nesting does not fit the stack above this
/// thread's limit (`l1::regex_fits`); the literals after it are not checked.
pub(crate) fn check(
    source: &str,
    tokens: &[Token],
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> Result<(), u32> {
    check_each(source, listed_literals(tokens), diagnostics)
}

/// A literal of more bytes is read by [`plain_nesting`] first. The tree of the parser takes 40 bytes and more
/// for each character, and one of its vectors holds `u32::MAX` bytes at most: more is a panic of oxc.
const LONG: usize = 1 << 16;

/// [`check`] of the literals at `literals` (start and end).
fn check_each(
    source: &str,
    literals: impl IntoIterator<Item = (u32, u32)>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> Result<(), u32> {
    // One scratch arena for all literals: the parsed patterns are not kept.
    let mut scratch: Option<Allocator> = None;
    for (start, end) in literals {
        let literal = &source[start as usize..end as usize];
        if literal.len() > LONG
            && let Some(nest) = plain_nesting(literal)
        {
            if !crate::l1::regex_fits(nest) {
                return Err(start);
            }
            continue;
        }
        if !crate::l1::regex_fits(nesting(literal)) {
            return Err(start);
        }
        let allocator = scratch.get_or_insert_with(|| crate::buffers::arena(0));
        if let Some(error) = check_literal(allocator, source, start, end) {
            diagnostics.push(error);
        }
        allocator.reset();
    }
    Ok(())
}

/// [`check`] of the one regex literal at `source[start..end]`, for the recognizer: true when it has
/// no error and at most `max_nest` nested groups and classes. The count is the same on each
/// stack; `regex_fits` alone is not, so the eval could pass and the first call fail. The caller
/// resets `arena`.
pub(crate) fn check_one(
    arena: &Allocator,
    source: &str,
    start: u32,
    end: u32,
    max_nest: u32,
) -> bool {
    let literal = &source[start as usize..end as usize];
    let plain = plain_nesting(literal);
    let nest = plain.unwrap_or_else(|| nesting(literal));
    debug_assert_eq!(nest, nesting(literal), "{literal}");
    let fits = nest <= max_nest && crate::l1::regex_fits(nest);
    if fits && plain.is_some() {
        debug_assert!(check_literal(arena, source, start, end).is_none());
        return true;
    }
    fits && check_literal(arena, source, start, end).is_none()
}

/// The [`nesting`] of a literal that has no error for sure: ASCII text with no `u` or `v` flag,
/// and only the forms of this table. `None`: something else, or an error.
///
/// | Form | Here |
/// |---|---|
/// | A term | A char that is no syntax char, `.`, a class, a group, an escape |
/// | An escape | `\d \D \w \W \s \S \t \n \r \f \v`, a digit, `\xHH`, `\uHHHH`, punctuation; outside a class `\b \B`, which is no term |
/// | A group | `(`, `(?:`; `(?=` and `(?!`, which are no terms |
/// | A quantifier | After a term: `*`, `+`, `?`, `{n}`, `{n,}`, `{n,m}` with n <= m of up to 9 digits; then a `?` |
/// | A class | Chars and escapes. The ends of a range are chars, in order |
fn plain_nesting(literal: &str) -> Option<u32> {
    let close = literal.rfind('/').filter(|&i| i > 0)?;
    let (pattern, flags) = (
        &literal.as_bytes()[1..close],
        &literal.as_bytes()[close + 1..],
    );
    let mut seen = 0u32;
    for flag in flags {
        let bit = 1 << (flag.checked_sub(b'a')?.min(31));
        if !b"dgimsy".contains(flag) || seen & bit != 0 {
            return None;
        }
        seen |= bit;
    }
    let mut p = Plain { rest: pattern };
    // One bit for each open group: it is a term.
    let (mut open, mut groups, mut deepest) = (0u64, 0u32, 0u32);
    // The last thing is a term with no quantifier.
    let mut term = false;
    while let Some(b) = p.next() {
        term = match b {
            b'\\' if p.rest.first().is_some_and(|b| matches!(b, b'b' | b'B')) => {
                p.next();
                false
            }
            b'\\' => {
                p.escape()?;
                true
            }
            b'[' => {
                deepest = deepest.max(groups + 1);
                p.class()?;
                true
            }
            b'(' => {
                let is_term = match p.rest {
                    [b'?', b':', ..] => Some(true),
                    [b'?', b'=' | b'!', ..] => Some(false),
                    [b'?', ..] => return None,
                    _ => None,
                };
                if is_term.is_some() {
                    p.rest = &p.rest[2..];
                }
                groups += 1;
                deepest = deepest.max(groups);
                if groups > u64::BITS {
                    return None;
                }
                open = open << 1 | u64::from(is_term.unwrap_or(true));
                false
            }
            b')' => {
                groups = groups.checked_sub(1)?;
                let is_term = open & 1 != 0;
                open >>= 1;
                is_term
            }
            b'|' | b'^' | b'$' => false,
            b'*' | b'+' | b'?' | b'{' => {
                if !term || (b == b'{' && !p.braces()) {
                    return None;
                }
                if p.rest.first() == Some(&b'?') {
                    p.next();
                }
                false
            }
            b']' | b'}' => return None,
            _ => b.is_ascii().then_some(true)?,
        };
    }
    (groups == 0).then_some(deepest)
}

/// The rest of the pattern of [`plain_nesting`].
struct Plain<'t> {
    rest: &'t [u8],
}

impl Plain<'_> {
    fn next(&mut self) -> Option<u8> {
        let (&b, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(b)
    }

    /// The escape after a `\`: its char, or `Some(None)` for a set of chars or a reference.
    fn escape(&mut self) -> Option<Option<u32>> {
        let b = self.next()?;
        Some(match b {
            b'd' | b'D' | b'w' | b'W' | b's' | b'S' | b'0'..=b'9' => None,
            b't' => Some(9),
            b'n' => Some(10),
            b'v' => Some(11),
            b'f' => Some(12),
            b'r' => Some(13),
            b'x' => Some(self.hex(2)?),
            b'u' => Some(self.hex(4)?),
            _ if b.is_ascii_punctuation() => Some(u32::from(b)),
            _ => return None,
        })
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        let (number, rest) = self.rest.split_at_checked(digits)?;
        self.rest = rest;
        number
            .iter()
            .try_fold(0, |n, &b| Some(n * 16 + char::from(b).to_digit(16)?))
    }

    /// The class after its `[`.
    fn class(&mut self) -> Option<()> {
        if self.rest.first() == Some(&b'^') {
            self.next();
        }
        loop {
            let from = match self.next()? {
                b']' => return Some(()),
                b => self.class_char(b)?,
            };
            if let [b'-', to, ..] = *self.rest
                && to != b']'
            {
                self.rest = &self.rest[2..];
                if from? > self.class_char(to)?? {
                    return None;
                }
            }
        }
    }

    fn class_char(&mut self, b: u8) -> Option<Option<u32>> {
        match b {
            // In a class a digit is a char.
            b'\\' if self.rest.first()?.is_ascii_digit() => None,
            b'\\' => self.escape(),
            _ => b.is_ascii().then_some(Some(u32::from(b))),
        }
    }

    /// The rest of a quantifier after its `{`.
    fn braces(&mut self) -> bool {
        let Some(least) = self.number() else {
            return false;
        };
        let most = match self.next() {
            Some(b'}') => return true,
            Some(b',') => self.number(),
            _ => return false,
        };
        self.next() == Some(b'}') && most.is_none_or(|most| least <= most)
    }

    fn number(&mut self) -> Option<u32> {
        let digits = self.rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let (number, rest) = self.rest.split_at(digits);
        self.rest = rest;
        Some(number.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
    }
}

/// The deepest group and class nesting of the regex literal `/pattern/flags`: the levels that
/// oxc_regular_expression recurses (the count of the pre-scan's regex scan, `prescan.rs`).
/// Without the `v` flag a class is 1 level; with it every unescaped `[` opens a class.
fn nesting(literal: &str) -> u32 {
    let Some(close) = literal.rfind('/').filter(|&i| i > 0) else {
        return 0;
    };
    let pattern = &literal.as_bytes()[1..close];
    let (mut groups, mut sets, mut in_class) = (0u32, 0u32, false);
    let (mut deepest, mut deepest_v) = (0u32, 0u32);
    let mut i = 0;
    while i < pattern.len() {
        match pattern[i] {
            b'\\' => i += 1,
            b'[' => {
                in_class = true;
                sets += 1;
                deepest = deepest.max(groups + 1);
                deepest_v = deepest_v.max(groups + sets);
            }
            b']' => {
                in_class = false;
                sets = sets.saturating_sub(1);
            }
            b'(' if !in_class => {
                groups += 1;
                deepest = deepest.max(groups);
                deepest_v = deepest_v.max(groups + sets);
            }
            b')' if !in_class => groups = groups.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    if literal[close + 1..].contains('v') {
        deepest_v
    } else {
        deepest
    }
}

/// Parse the regex literal at `source[start..end]` (`/pattern/flags`). Returns its error.
fn check_literal(
    allocator: &Allocator,
    source: &str,
    start: u32,
    end: u32,
) -> Option<OxcDiagnostic> {
    let literal = &source[start as usize..end as usize];
    debug_assert!(literal.starts_with('/'));
    // The flags are ASCII letters, digits, `$` and `_`, and (since oxc 0.162) non-ASCII
    // identifier parts that the lexer reports as invalid flags (oxc lexer read_regex): no `/`,
    // so the last `/` closes the pattern. The opening `/` is at index 0.
    let close = literal.rfind('/').filter(|&i| i > 0)?;
    let pattern_end = start + u32::try_from(close).ok()?;
    // As oxc_parser parse_literal_regexp: the pattern starts after the opening `/`, the flags
    // after the closing `/`.
    let pattern_start = start + 1;
    let flags_start = pattern_end + 1;
    let pattern = &source[pattern_start as usize..pattern_end as usize];
    let flags = &source[flags_start as usize..end as usize];
    #[cfg(test)]
    LITERAL_PARSES.with(|n| n.set(n.get() + 1));
    let options = Options {
        pattern_span_offset: pattern_start,
        flags_span_offset: flags_start,
    };
    pattern_error(allocator, pattern, flags, options)
}

/// The error of a pattern with its flags: that of oxc, and what oxc takes and node does not. The one
/// check of a literal, also for the second parse of the lone-surrogate shim (`surrogate.rs`).
pub(crate) fn pattern_error(
    allocator: &Allocator,
    pattern: &str,
    flags: &str,
    options: Options,
) -> Option<OxcDiagnostic> {
    let pattern_start = options.pattern_span_offset;
    match LiteralParser::new(allocator, pattern, Some(flags), options)
        .parse()
        .err()
    {
        None => unicode_mode_escape_error(pattern, flags, pattern_start),
        Some(e) if e.message.ends_with(TOO_LARGE_QUANTIFIER) => {
            // FE-RX-BIGQUANT: check the same text with each too large braced number made
            // small (same length, same order), so the spans of any other error stay right.
            let small = small_quantifier_numbers(pattern, flags)?;
            LiteralParser::new(allocator, &small, Some(flags), options)
                .parse()
                .err()
                .or_else(|| unicode_mode_escape_error(pattern, flags, pattern_start))
        }
        Some(e) => Some(e),
    }
}

/// The end of oxc_regular_expression 0.165's message for a braced quantifier number above
/// 2^53 - 1.
const TOO_LARGE_QUANTIFIER: &str = "Number is too large in braced quantifier";

/// oxc_regular_expression 0.165's limit for a braced quantifier number (2^53 - 1).
const MAX_QUANTIFIER: u64 = 9_007_199_254_740_991;

/// The early errors of Unicode mode (`u` or `v`) that oxc_regular_expression 0.165 does not
/// report (route FE-RX-BUFBOUND, and the `[\c]` case of the M7-P4 regexp fuzz target):
///
/// | Text | oxc 0.165 | ECMA-262 (node v26.13.0) |
/// |---|---|---|
/// | `\A`, `\z`, `\Z` | the assertions of the TC39 buffer boundaries proposal | IdentityEscape[+UnicodeMode] is only SyntaxCharacter or `/` (22.2.1): SyntaxError ("Invalid escape") |
/// | `\c` with no ASCII letter after it, in a class (`[\c]`, `[\c_]`) | the Annex B ClassControlLetter form | ClassControlLetter is `[~UnicodeMode]` only (B.1.2): SyntaxError ("Invalid Unicode escape") |
/// | `\p{sc=Jurc}` and the other [`UNICODE_18_SCRIPTS`] (oxc 0.165) | the scripts of Unicode 18.0.0 | SyntaxError in node 24 ("Invalid property name"): the RegExp engine has the tables of Unicode 17.0.0 (H26) |
///
/// One scan: in Unicode mode every `\` starts an escape of one character, also in classes
/// and in `\q{}`, so these forms are errors wherever they are.
fn unicode_mode_escape_error(pattern: &str, flags: &str, start: u32) -> Option<OxcDiagnostic> {
    if !flags.contains(['u', 'v']) {
        return None;
    }
    let mut chars = pattern.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '\\' {
            continue;
        }
        let (j, d) = chars.next()?;
        // `p{name=value}`: oxc took the literal, so the name is `Script` or `Script_Extensions`.
        if matches!(d, 'p' | 'P')
            && let Some((name, value)) = pattern[j..]
                .split_once('}')
                .and_then(|(property, _)| property.split_once('='))
            && UNICODE_18_SCRIPTS.contains(&value)
        {
            let from = start + u32::try_from(j + name.len() + 1).ok()?;
            let to = from + u32::try_from(value.len()).ok()?;
            return Some(
                OxcDiagnostic::error("Invalid regular expression: Invalid unicode property name")
                    .with_label(Span::new(from, to)),
            );
        }
        let bad = match d {
            'A' | 'z' | 'Z' => true,
            'c' => !chars.peek().is_some_and(|&(_, l)| l.is_ascii_alphabetic()),
            _ => false,
        };
        if bad {
            let from = start + u32::try_from(i).ok()?;
            let to = start + u32::try_from(j + d.len_utf8()).ok()?;
            return Some(
                OxcDiagnostic::error("Invalid regular expression: Invalid escape sequence")
                    .with_label(Span::new(from, to)),
            );
        }
    }
    None
}

/// The names of the scripts that Unicode 18.0.0 adds. They go when the tables of the RegExp engine
/// move to it.
const UNICODE_18_SCRIPTS: [&str; 5] = ["Jurc", "Jurchen", "Pcun", "Proto_Cuneiform", "Seal"];

/// The digits of a braced quantifier number, compared by value (leading zeros do not count).
fn digits_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// True if the digits are above [`MAX_QUANTIFIER`].
fn too_large(digits: &str) -> bool {
    digits.parse::<u64>().map_or(true, |v| v > MAX_QUANTIFIER)
}

/// `value` as `len` digits with leading zeros (the caller makes sure it fits).
fn padded(value: u64, len: usize) -> String {
    format!("{value:0len$}")
}

/// `pattern` with each braced quantifier (`{n}`, `{n,}`, `{n,m}` outside classes and
/// escapes) whose number is above 2^53 - 1 given same-length numbers at or below it, in the
/// same order (ECMA-262 22.2.1.1 has only the "n > m" early error; node v26.13.0 takes
/// `/a{9007199254740992}/`). `None` if no number changes.
///
/// Classes: with `v` they nest (a depth count); else the first `]` closes the class.
/// Escapes: with `u` or `v`, `\u{..}`, `\p{..}` and `\P{..}` hold braces that are no
/// quantifier. Without `u` and `v`, `\u` and `\p` are identity escapes, and a `{` after them
/// can start a quantifier.
fn small_quantifier_numbers(pattern: &str, flags: &str) -> Option<String> {
    let unicode = flags.contains(['u', 'v']);
    let sets = flags.contains('v');
    let b = pattern.as_bytes();
    let mut out = b.to_vec();
    let mut changed = false;
    let mut class_depth = 0_usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                if unicode
                    && matches!(b.get(i + 1), Some(b'u' | b'p' | b'P'))
                    && b.get(i + 2) == Some(&b'{')
                {
                    i = b[i..]
                        .iter()
                        .position(|&x| x == b'}')
                        .map_or(b.len(), |p| i + p + 1);
                } else {
                    i += 2;
                }
                continue;
            }
            b'[' if sets => class_depth += 1,
            b'[' => class_depth = 1,
            b']' => class_depth = class_depth.saturating_sub(1),
            b'{' if class_depth == 0 => {
                let rest = &pattern[i + 1..];
                let n_len = rest.bytes().take_while(u8::is_ascii_digit).count();
                if n_len > 0 {
                    let n = &rest[..n_len];
                    let after = &rest[n_len..];
                    let (m, close) = if let Some(r) = after.strip_prefix(',') {
                        let m_len = r.bytes().take_while(u8::is_ascii_digit).count();
                        (Some(&r[..m_len]), r[m_len..].starts_with('}'))
                    } else {
                        (None, after.starts_with('}'))
                    };
                    let m = m.filter(|m| !m.is_empty());
                    if close && (too_large(n) || m.is_some_and(too_large)) {
                        let (n2, m2) = match m {
                            None => (padded(1, n.len()), None),
                            Some(m) if digits_cmp(n, m).is_gt() => {
                                (padded(2, n.len()), Some(padded(1, m.len())))
                            }
                            // n <= m: n stays (it is small when m is the large one).
                            Some(m) if !too_large(n) => {
                                let v = n.trim_start_matches('0');
                                (n.to_string(), Some(padded(v.parse().unwrap_or(0), m.len())))
                            }
                            Some(m) => (padded(1, n.len()), Some(padded(1, m.len()))),
                        };
                        let at = i + 1;
                        out[at..at + n.len()].copy_from_slice(n2.as_bytes());
                        if let (Some(m), Some(m2)) = (m, m2) {
                            let m_at = at + n.len() + 1;
                            out[m_at..m_at + m.len()].copy_from_slice(m2.as_bytes());
                        }
                        changed = true;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    if !changed {
        return None;
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use ep9_bytecode::{EvalContext, FunctionCtorKind};
    use oxc_parser::config::TokensParserConfig;
    use oxc_parser::{ParseOptions, Parser};
    use oxc_span::SourceType;

    use super::*;
    use crate::{
        CodegenError, CompileError, CompileOptions, SourceOpts, Strictness, compile, compile_eval,
        compile_function_ctor,
    };

    /// The shape of the fuzz triage (section 7): 200 x `(a=` around one regex literal with
    /// 200 nested groups and 150 alternatives that all name a group `a`.
    fn triage_shape() -> String {
        let groups = vec!["(?<a>x)"; 150].join("|");
        format!(
            "{}/{}{groups}{}/{}",
            "(a=".repeat(200),
            "(".repeat(200),
            ")".repeat(200),
            ")".repeat(200)
        )
    }

    /// Run `f` on the front-end worker and return the `LiteralParser` runs it made. The
    /// counter is per thread, and the compile entry points run inline on the worker.
    fn parses_during(f: impl FnOnce() + Send + 'static) -> usize {
        crate::worker::run(crate::stack::WORKER_STACK_BYTES, move || {
            let before = literal_parses();
            f();
            literal_parses() - before
        })
        .expect("worker")
    }

    fn is_ok<T>(result: &Result<T, CodegenError>) -> bool {
        result.is_ok()
    }

    #[test]
    fn each_literal_is_parsed_once_in_eval() {
        let src = triage_shape();
        let n = parses_during(move || {
            let r = compile_eval(&src, &EvalContext::default(), CompileOptions::default());
            assert!(is_ok(&r), "{:?}", r.err());
        });
        // Before the fix, oxc parsed this pattern 201 times (inside oxc, not counted here).
        assert_eq!(n, 1);
    }

    #[test]
    fn each_literal_is_parsed_once_in_a_script() {
        let src = triage_shape();
        let n = parses_during(move || {
            let r = compile(
                &src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            );
            assert!(is_ok(&r), "{:?}", r.err());
        });
        assert_eq!(n, 1);
    }

    #[test]
    fn each_literal_is_parsed_once_per_function_ctor_text() {
        let src = triage_shape();
        let n = parses_during(move || {
            let r = compile_function_ctor(
                FunctionCtorKind::Normal,
                "",
                &src,
                CompileOptions::default(),
            );
            assert!(is_ok(&r), "{:?}", r.err());
        });
        // The body is in two texts: wrapper (b) and the joined text (c). The parameter text
        // (a) has no literal.
        assert_eq!(n, 2);
    }

    #[test]
    fn the_count_is_one_per_literal() {
        let n = parses_during(|| {
            let r = compile_eval(
                "(a=(a=/x/)); /y/g; [/z/u, /(?<n>.)/v]",
                &EvalContext::default(),
                CompileOptions::default(),
            );
            assert!(is_ok(&r), "{:?}", r.err());
        });
        assert_eq!(n, 4);
    }

    #[test]
    fn a_regex_error_in_a_deep_chain_stays_a_syntax_error() {
        // The literal is below AST_CAP member levels. The AST is too deep (layer 2), but the
        // regex error comes first, as with oxc's own regex parse.
        let src = format!("/(/{}", ".a".repeat(crate::AST_CAP as usize + 1));
        let r = compile_eval(&src, &EvalContext::default(), CompileOptions::default());
        assert!(
            matches!(r, Err(CodegenError::Compile(CompileError::Syntax(_)))),
            "{:?}",
            r.err()
        );
        let r = crate::check_early_errors(&src, SourceOpts::script(Strictness::Sloppy));
        assert!(matches!(r, Err(CompileError::Syntax(_))), "{r:?}");
    }

    #[test]
    fn nesting_counts_the_levels_of_the_regex_parser() {
        for (literal, levels) in [
            ("/a/", 0),
            ("/(a)(b)(c)/", 1),
            ("/((a))/g", 2),
            ("/[[[a]/", 1),
            ("/[[a]&&[b]]/v", 2),
            ("/([a(b)])/", 2),
            ("/\\(\\[(a)/u", 1),
            ("/(?<n>(?=(?:x)))/", 3),
        ] {
            assert_eq!(nesting(literal), levels, "{literal}");
        }
    }

    fn has_error(literal: &str) -> bool {
        let end = literal.len() as u32;
        check_literal(&crate::buffers::arena(literal.len()), literal, 0, end).is_some()
    }

    #[test]
    fn the_plain_forms_need_no_parser() {
        for (literal, nest) in [
            ("/a/", 0),
            ("/^\\s*(?:a|b+?)$/gi", 1),
            ("/[^a-z\\d_-]/", 1),
            ("/([\\]\\/[]{2,3}?)(?=x)/m", 2),
            ("/[--a][a-][-a]/", 1),
            ("/\\bfoo\\B.\\1\\0/s", 0),
            ("/\\x41{3}\\u0041{3,}/", 0),
            ("/[\\x41-\\u005a]|/dy", 1),
            ("/(?!a)|()/", 1),
        ] {
            assert_eq!(plain_nesting(literal), Some(nest), "{literal}");
            assert_eq!(nesting(literal), nest, "{literal}");
            assert!(!has_error(literal), "{literal}");
        }
        // Each way to the parser, for a literal with no error and for one with an error.
        for (literal, error) in [
            ("/a/u", false),
            ("/a/gg", true),
            ("/a/x", true),
            ("/caf\u{e9}/", false),
            ("/[\u{e9}]/", false),
            ("/\\cA/", false),
            ("/\\k<a>/", false),
            ("/(?<a>x)\\k<b>/", true),
            ("/[\\b]/", false),
            ("/[\\0-1]/", false),
            ("/[\\d-z]/", false),
            ("/[z-a]/", true),
            ("/[z-\\x41]/", true),
            ("/\\u{61}/", false),
            ("/\\u41/", false),
            ("/\\x4/", false),
            ("/(?<a>x)/", false),
            ("/(?i:x)/", false),
            ("/(?=a)*/", false),
            ("/(?<=a)*/", true),
            ("/*a/", true),
            ("/a**/", true),
            ("/^*/", true),
            ("/\\b+/", true),
            ("/a|+/", true),
            ("/(+)/", true),
            ("/a{2,1}/", true),
            ("/a{0123456789}/", false),
            ("/a{,3}/", false),
            ("/a{/", false),
            ("/{1}/", true),
            ("/a}/", false),
            ("/a]/", false),
            ("/(a/", true),
            ("/a)/", true),
        ] {
            assert_eq!(plain_nesting(literal), None, "{literal}");
            assert_eq!(has_error(literal), error, "{literal}");
        }
        let deep = |n: usize| format!("/{}{}/", "(".repeat(n), ")".repeat(n));
        assert_eq!(plain_nesting(&deep(64)), Some(64));
        assert_eq!(plain_nesting(&deep(65)), None);
    }

    /// Every short pattern of these pieces: a plain one has no error.
    #[test]
    fn a_plain_literal_has_no_error() {
        const PIECES: [&str; 22] = [
            "a", "z", "-", "[", "]", "^", "(", ")", "?", ":", "=", "!", "*", "{", "}", "1", ",",
            "\\", "\\d", "\\b", "|", "\\x41",
        ];
        let n = PIECES.len();
        let mut plain = 0;
        let mut check = |ids: &[usize]| {
            let pattern: String = ids.iter().map(|&i| PIECES[i]).collect();
            // The lexer ends a literal at the first `/` that is no part of an escape or a class.
            let literal = format!("/{pattern}/");
            if let Some(nest) = plain_nesting(&literal) {
                assert!(!has_error(&literal), "{literal}");
                assert_eq!(nest, nesting(&literal), "{literal}");
                plain += 1;
            }
        };
        for i in 0..n * n * n {
            check(&[i / n / n, i / n % n, i % n]);
        }
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..4_000 {
            let ids: [usize; 9] = std::array::from_fn(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 32) as usize % n
            });
            check(&ids);
        }
        assert!(plain > 1_000, "{plain}");
    }

    #[test]
    fn the_regexp_tokens_are_the_regex_literals_of_the_ast() {
        // Rewinds (arrow heads, `async` arrows, object patterns), `/=`, classes with `/`,
        // escapes and division next to literals.
        for src in [
            "(a=(a=(a=/x/)))",
            "(a = /x/) => a; (b = /y/)",
            "async (a = /x/) => a; async(/y/)",
            "({a = /x/} = {}); ({b: /y/})",
            "x = /=/; y /= 2; z = a / b / c",
            "/[/]/; /\\//; /a/g.source / 2",
            "for (const r of [/a/, /b/]) r; `${/c/}`",
            "class C { static #r = /d/; m(x = /e/) { return x; } }",
        ] {
            let allocator = crate::buffers::arena(src.len());
            let parsed = Parser::new(&allocator, src, SourceType::script())
                .with_options(ParseOptions::default())
                .with_config(TokensParserConfig)
                .parse();
            assert!(!parsed.diagnostics.has_errors(), "{src}");
            let tokens: Vec<(u32, u32)> = listed_literals(&parsed.tokens).collect();
            assert!(!tokens.is_empty(), "{src}");
            let ast = crate::depth::regex_literals(&parsed.program);
            assert_eq!(tokens, ast, "{src}");
        }
    }

    /// The errors of the regex literals, and of the others, of a script. `listed`: with a token list.
    fn errors(src: &str, listed: bool) -> Vec<String> {
        crate::l1::with_limit(crate::stack::WORKER_STACK_BYTES, || {
            let allocator = crate::buffers::arena(src.len());
            let script = SourceType::script();
            let parsed = parse_listed(&allocator, src, script, Literals::Unknown, listed);
            let errors = match &parsed {
                Ok(parsed) => &parsed.diagnostics,
                #[cfg(debug_assertions)]
                Err(Stopped::Fatal(errors)) => errors,
                Err(stop) => panic!("{src}: {stop:?}"),
            };
            errors.errors().map(|e| format!("{e:?}")).collect()
        })
    }

    #[test]
    fn a_text_with_no_token_list_has_the_same_errors() {
        for (src, count) in [
            ("/(/; /)/; /a/g; /[z-a]/", 3),
            ("(a = /(?<a>x)(?<a>y)/) => a; async (b = /(/) => b", 2),
            (
                "function f(a = /\\p{Foo}/u) { return `${/a/uv}`; } x = 1 / 2 / 3",
                3,
            ),
            ("x = /a/; y = /[/]b/.source / 2", 0),
        ] {
            let listed = errors(src, true);
            assert_eq!(listed.len(), count, "{src}: {listed:?}");
            assert_eq!(listed, errors(src, false), "{src}");
        }
    }

    #[test]
    fn a_long_literal_is_checked() {
        let long = "x".repeat(LONG);
        for (tail, count) in [("", 0), ("(?:a)+", 0), ("(", 1), ("(?<a>b)\\k<c>", 1)] {
            let src = format!("a = /{long}{tail}/g");
            assert_eq!(errors(&src, true).len(), count, "{tail}");
        }
    }

    #[test]
    fn spans_and_flags_match_oxc_parser() {
        // For each literal, the diagnostics of check() equal those of oxc_parser with
        // parse_regular_expression on: the same message, the same labels (span offsets), the
        // same flags handling (`u`, `v`, both).
        for src in [
            "/(?<a>x)(?<a>y)/",
            "x = /=(/",
            "\"\u{e9}\";\n  /(?<a>x)(?<a>y)/g",
            "/a/uv",
            "/[a&&&b]/v",
            "/\\p{Foo}/u",
            "/{/u",
            "/{/",
            "/(?<a>.)\\k<b>/",
            "/(?i-i:a)/",
            "/a{2,1}/",
            "/(/; /)/; /[z-a]/",
            "/\\u{1F600}/u; /\\u{1F600}/",
            "/[\\q{abc}]/v; /[\\q{abc}]/u",
        ] {
            let old_allocator = crate::buffers::arena(src.len());
            let old = Parser::new(&old_allocator, src, SourceType::script())
                .with_options(ParseOptions {
                    parse_regular_expression: true,
                    ..ParseOptions::default()
                })
                .parse();
            let allocator = crate::buffers::arena(src.len());
            let parsed = Parser::new(&allocator, src, SourceType::script())
                .with_config(TokensParserConfig)
                .parse();
            let mut new: Vec<OxcDiagnostic> = parsed.diagnostics.errors().cloned().collect();
            check(src, &parsed.tokens, &mut new).expect("this test thread has no stack limit");
            let render = |d: &OxcDiagnostic| {
                let labels: Vec<(u32, u32)> =
                    d.labels.iter().map(|l| (l.offset(), l.len())).collect();
                format!("{} {labels:?}", d.message)
            };
            let mut want: Vec<String> = old.diagnostics.errors().map(render).collect();
            let mut got: Vec<String> = new.iter().map(render).collect();
            want.sort();
            got.sort();
            assert_eq!(got, want, "{src}");
        }
    }

    /// Fuzz crash of fuzz.yml run 41579263254 (frontend_compile; M6-ORCH-23): a fatal error
    /// in a decorator moves the oxc lexer to the end of the text, and `export default` then
    /// reads the current `/` as a regex literal. With tokens on, oxc_parser 0.165
    /// debug-asserts (lexer/mod.rs:515), so [`parse`] runs a tokens-off pass first when
    /// debug assertions are on. The debug and the release test runs (CI runs both) must give
    /// the same SyntaxError, with no panic, at each entry point: the messages below are the
    /// release messages of the one-pass parse.
    #[test]
    fn a_slash_after_a_fatal_error_is_a_syntax_error() {
        fn first(r: Result<(), CompileError>) -> String {
            match r {
                Err(CompileError::Syntax(e)) => e.first().to_string(),
                other => panic!("not a SyntaxError: {other:?}"),
            }
        }
        fn first_of<T>(r: Result<T, CodegenError>) -> String {
            match r {
                Err(CodegenError::Compile(e)) => first(Err(e)),
                Err(e) => panic!("not a SyntaxError: {e:?}"),
                Ok(_) => panic!("compiled"),
            }
        }
        const MSG: &str = "SyntaxError: Invalid regular expression: missing /";
        // (text, the position of compile, check_early_errors and eval; of the Function body)
        for (src, at, body_at) in [
            ("export default@import/f", "1:23", "4:2"),
            ("export default @new.x/f", "1:23", "4:2"),
            ("export default @import.x /=f", "1:27", "4:1"),
        ] {
            let want = format!("{at}: {MSG}");
            for opts in [
                SourceOpts::script(Strictness::Sloppy),
                SourceOpts::script(Strictness::Strict),
                SourceOpts::module(),
            ] {
                let got = first_of(compile(src, opts, CompileOptions::default()));
                assert_eq!(got, want, "compile {src} {opts:?}");
                let got = first(crate::check_early_errors(src, opts));
                assert_eq!(got, want, "check_early_errors {src} {opts:?}");
            }
            let got = first_of(compile_eval(
                src,
                &EvalContext::default(),
                CompileOptions::default(),
            ));
            assert_eq!(got, want, "eval {src}");
            let got = first_of(compile_function_ctor(
                FunctionCtorKind::Normal,
                "",
                src,
                CompileOptions::default(),
            ));
            assert_eq!(got, format!("{body_at}: {MSG}"), "Function body {src}");
        }
    }
}
