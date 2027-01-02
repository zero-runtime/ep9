//! The patterns of `fs.glob` (`glob/walk.rs`), of `path.matchesGlob` and of the option `ignore` of `fs.watch` (ported
//! from minimatch 10 as Node.js v24.22.1 has it in `deps/minimatch/index.js`, with its brace-expansion and
//! balanced-match; `THIRD-PARTY-LICENSE`, "minimatch").
//!
//! ```text
//!  compile("src/{a,b}/**/[a-c]*.js")
//!    braces    ─► "src/a/**/[a-c]*.js", "src/b/**/[a-c]*.js"   expand
//!    parts     ─► [src, a, **, [a-c]*.js] ..                   first_phase, second_phase: fewer lists
//!    each part ─► a text | ** | a usual form (`*.js`) | a RegExp  ^(?!\.)[a-c][^/]*?\.js$   Tree: the text of the RegExp
//!  matches(name) ─► the parts of the name against each list    match_list, match_sections
//! ```
//!
//! The options are those that node gives: `nocase` on macOS and Windows, `windowsPathsNoEscape` (a `\` is a `/`),
//! `nonegate`, `nocomment`, level 2 of the optimization; [`Rules`] has the ones that are not the same for all users.
//! [`Compiled`] is Rust data; its RegExps, which only a part with `[..]`, `+(..)` or the like needs, stand in a record
//! of the VM.

// (an index is one that a search or a loop over the same list gave, or the number of a node of the tree)
#![allow(clippy::indexing_slicing)]

pub(super) mod walk;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::take;
use std::rc::Rc;

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsArray, JsObject, JsResult, Local};

use super::super::shared;
use crate::keep;

const NOCASE: bool = cfg!(any(target_os = "macos", windows));

/// The pattern needs too much: minimatch ends with `RangeError`, or with no memory.
#[derive(Debug)]
struct TooBig;
type Made<T> = Result<T, TooBig>;

/// minimatch's `MAX_PATTERN_LENGTH`
const LONGEST: usize = 1024 * 64;
/// How deep groups can be inside each other: node's stack ends too.
const DEEPEST: usize = 500;
/// The most texts and characters that braces can give (`EXPANSION_MAX`, `EXPANSION_MAX_LENGTH`).
const MOST: usize = 100_000;
const MOST_LENGTH: usize = 4_000_000;

// ---- braces --------------------------------------------------------------------------------------

/// `balanced("{", "}", s)`: the places of the first pair.
fn balanced(s: &[char]) -> Option<(usize, usize)> {
    let find = |c: char, from: usize| {
        let rest = s.get(from..)?;
        rest.iter().position(|x| *x == c).map(|at| at + from)
    };
    let mut open = find('{', 0);
    let first = open?;
    let mut shut = find('}', first + 1);
    shut?;
    let mut begs = Vec::new();
    let (mut left, mut right) = (s.len(), None);
    let mut i = open;
    while let Some(at) = i {
        if i == open {
            begs.push(at);
            open = find('{', at + 1);
        } else if let [only] = begs[..] {
            return shut.map(|shut| (only, shut));
        } else {
            if let Some(beg) = begs.pop()
                && beg < left
            {
                left = beg;
                right = shut;
            }
            shut = find('}', at + 1);
        }
        i = match (open, shut) {
            (Some(a), Some(b)) if a < b => open,
            (Some(_), None) => None,
            _ => shut,
        };
    }
    match (begs.is_empty(), right) {
        (false, Some(right)) => Some((left, right)),
        _ => None,
    }
}

/// `parseCommaParts`: `a,{b,c},d` ─► `a`, `{b,c}`, `d`
fn comma_parts(mut s: &[char]) -> Vec<Vec<char>> {
    let mut parts: Vec<Vec<char>> = vec![Vec::new()];
    loop {
        let (pre, group, post) = match balanced(s) {
            Some((a, b)) => (
                s.get(..a).unwrap_or_default(),
                s.get(a..=b).unwrap_or_default(),
                s.get(b + 1..).unwrap_or_default(),
            ),
            None => (s, &[][..], &[][..]),
        };
        for (i, part) in pre.split(|c| *c == ',').enumerate() {
            if i > 0 {
                parts.push(Vec::new());
            }
            if let Some(last) = parts.last_mut() {
                last.extend(part);
            }
        }
        if let Some(last) = parts.last_mut() {
            last.extend(group);
        }
        if post.is_empty() {
            return parts;
        }
        s = post;
    }
}

/// `/^-?\d+$/`
fn as_number(s: &[char]) -> Option<f64> {
    let digits = s.strip_prefix(&['-']).unwrap_or(s);
    if digits.is_empty() || !digits.iter().all(char::is_ascii_digit) {
        return None;
    }
    s.iter().collect::<String>().parse().ok()
}

/// The values of `1..5`, `a..e`, `01..10..2`; `None`: `body` is no sequence.
fn sequence(body: &[char]) -> Option<Vec<Vec<char>>> {
    let mut parts: Vec<&[char]> = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.windows(2).position(|w| *w == ['.', '.']) {
        parts.push(rest.get(..at)?);
        rest = rest.get(at + 2..)?;
    }
    parts.push(rest);
    let (from, to, step) = match parts[..] {
        [from, to] => (from, to, 1.0),
        [from, to, step] => (from, to, as_number(step)?.abs().max(1.0)),
        _ => return None,
    };
    let numbers = as_number(from).zip(as_number(to));
    let letters = match (from, to) {
        ([a], [b]) if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
            Some((f64::from(*a as u32), f64::from(*b as u32)))
        }
        _ => None,
    };
    let (x, y) = numbers.or(letters)?;
    let width = from.len().max(to.len());
    // (`isPadded`: /^-?0\d/)
    let pad = parts.iter().any(|p| {
        let digits = p.strip_prefix(&['-']).unwrap_or(p);
        matches!(digits, ['0', d, ..] if d.is_ascii_digit())
    });
    let (mut out, mut length, mut i) = (Vec::new(), 0, x);
    while (if y < x { i >= y } else { i <= y }) && out.len() < MOST {
        let text: Vec<char> = if letters.is_some() && numbers.is_none() {
            let c = char::from_u32(i as u32).unwrap_or_default();
            // (a `\` between `Z` and `a` is nothing)
            if c == '\\' { Vec::new() } else { vec![c] }
        } else {
            let text = if pad {
                let minus = if i < 0.0 { "-" } else { "" };
                format!("{minus}{:0>1$}", i.abs(), width - minus.len())
            } else {
                format!("{}", i + 0.0)
            };
            text.chars().collect()
        };
        length += text.len();
        if length > MOST_LENGTH {
            break;
        }
        out.push(text);
        let next = if y < x { i - step } else { i + step };
        // (a number so large that a step changes nothing: node goes on to the limit)
        i = next;
    }
    Some(out)
}

/// `combine`: each of `acc`, then `pre`, then each of `values`.
fn combine(
    acc: &[Vec<char>],
    pre: &[char],
    values: &[Vec<char>],
    drop_empty: bool,
) -> Vec<Vec<char>> {
    let (mut out, mut length) = (Vec::new(), 0);
    for a in acc {
        for v in values {
            if out.len() >= MOST {
                return out;
            }
            let text = [a, pre, v].concat();
            if drop_empty && text.is_empty() {
                continue;
            }
            length += text.len();
            if length > MOST_LENGTH {
                return out;
            }
            out.push(text);
        }
    }
    out
}

/// A `{` and a `}` that are no group (`escOpen`, `escClose`): characters that no text has.
const PLAIN_OPEN: char = '\u{10FFFE}';
const PLAIN_SHUT: char = '\u{10FFFF}';

/// `expand_`
fn expand(s: &[char], mut is_top: bool, depth: usize) -> Made<Vec<Vec<char>>> {
    if depth > DEEPEST {
        return Err(TooBig);
    }
    let mut s = s.to_vec();
    let mut acc = vec![Vec::new()];
    let (mut drop_empty, mut first) = (false, true);
    let nothing = [Vec::new()];
    loop {
        let Some((a, b)) = balanced(&s) else {
            return Ok(combine(&acc, &s, &nothing, drop_empty));
        };
        let pre = s.get(..a).unwrap_or_default().to_vec();
        let body = s.get(a + 1..b).unwrap_or_default().to_vec();
        let post = s.get(b + 1..).unwrap_or_default().to_vec();
        let group = |body: &[char]| [&['{'], body, &['}']].concat();
        let drops = drop_empty && post.is_empty();
        if pre.last() == Some(&'$') {
            acc = combine(&acc, &[pre, group(&body)].concat(), &nothing, drops);
            first = false;
        } else {
            let sequence = sequence(&body);
            if sequence.is_none() && !body.contains(&',') {
                // (`{a},b}`: /,(?!,).*\}/ in the rest)
                let comma = (0..post.len()).find(|i| {
                    post.get(*i) == Some(&',') && post.get(i + 1).is_some_and(|c| *c != ',')
                });
                let shuts = comma.is_some_and(|i| post.iter().skip(i + 1).any(|c| *c == '}'));
                if shuts {
                    s = [&pre[..], &['{'], &body, &[PLAIN_SHUT], &post].concat();
                    is_top = true;
                    continue;
                }
                let rest = [pre, group(&body), post].concat();
                return Ok(combine(&acc, &rest, &nothing, drop_empty));
            }
            if take(&mut first) {
                drop_empty = is_top && sequence.is_none();
            }
            let drops = drop_empty && post.is_empty();
            let values = match sequence {
                Some(values) => values,
                None => {
                    let mut parts = comma_parts(&body);
                    if let [only] = &parts[..] {
                        parts = expand(only, false, depth + 1)?
                            .iter()
                            .map(|v| group(v))
                            .collect();
                        if let [only] = &parts[..] {
                            acc = combine(&acc, &[&pre[..], only].concat(), &nothing, drops);
                            if post.is_empty() {
                                return Ok(acc);
                            }
                            s = post;
                            continue;
                        }
                    }
                    let no_empty = drops && pre.is_empty() && acc.iter().all(Vec::is_empty);
                    let (mut values, mut length) = (Vec::new(), 0);
                    'all: for part in &parts {
                        for v in expand(part, false, depth + 1)? {
                            if no_empty && v.is_empty() {
                                continue;
                            }
                            length += v.len();
                            if values.len() >= MOST || length > MOST_LENGTH {
                                break 'all;
                            }
                            values.push(v);
                        }
                    }
                    values
                }
            };
            acc = combine(&acc, &pre, &values, drops);
        }
        if post.is_empty() {
            return Ok(acc);
        }
        s = post;
    }
}

/// `braceExpand(pattern)`, each text once.
fn braces(pattern: &str) -> Made<Vec<String>> {
    // (/\{(?:(?!\{).)*\}/)
    let is_end = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}' | '{');
    let has = pattern.match_indices('{').any(|(i, _)| {
        let rest = pattern.get(i + 1..).unwrap_or_default();
        rest.split(is_end).next().is_some_and(|s| s.contains('}'))
    });
    if !has {
        return Ok(vec![pattern.to_owned()]);
    }
    let mut text: Vec<char> = pattern.chars().collect();
    // (`{}` at the start is no group)
    if let [open @ '{', shut @ '}', ..] = &mut text[..] {
        (*open, *shut) = (PLAIN_OPEN, PLAIN_SHUT);
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for text in expand(&text, true, 0)? {
        let plain = |c| match c {
            PLAIN_OPEN => '{',
            PLAIN_SHUT => '}',
            c => c,
        };
        let text: String = text.into_iter().map(plain).collect();
        if seen.insert(text.clone()) {
            out.push(text);
        }
    }
    Ok(out)
}

// ---- the lists of parts --------------------------------------------------------------------------

type PathParts = Vec<String>;

/// `slashSplit`: many slashes are one, but for the two before the name of a server (Windows).
fn split(text: &str, windows: bool) -> PathParts {
    let mut out: PathParts = vec![String::new()];
    if windows && text.starts_with("//") && text[2..].starts_with(|c| c != '/') {
        out.push(String::new());
    }
    let mut was_slash = false;
    for c in text.chars() {
        let is_slash = c == '/';
        if !is_slash && let Some(last) = out.last_mut() {
            last.push(c);
        } else if !was_slash {
            out.push(String::new());
        }
        was_slash = is_slash;
    }
    out
}

/// `C:`
fn is_drive(part: &str) -> bool {
    matches!(part.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

/// Takes `.` and empty parts out, but for the first and the last one; true: it did something.
fn drop_dots(parts: &mut PathParts) -> bool {
    let before = parts.len();
    let mut i = 1;
    while i + 1 < parts.len() {
        let is_root = i == 1 && parts[0].is_empty() && parts[1].is_empty();
        if !is_root && matches!(parts[i].as_str(), "." | "") {
            parts.remove(i);
        } else {
            i += 1;
        }
    }
    if let [first, last] = &parts[..]
        && first == "."
        && (last == "." || last.is_empty())
    {
        parts.pop();
    }
    parts.len() != before
}

/// `a/..` ─► nothing. `in_pattern`: `x/../**` keeps a `.` in its place.
fn drop_parents(parts: &mut PathParts, in_pattern: bool, windows: bool) -> bool {
    let (mut did, mut from) = (false, 1);
    while let Some(at) = (from..parts.len()).find(|i| parts[*i] == "..") {
        from = at + 1;
        // (a pattern loses its drive: as in minimatch)
        let is_root =
            |p: &str| matches!(p, "" | "." | ".." | "**") || windows && !in_pattern && is_drive(p);
        if at == 0 || is_root(&parts[at - 1]) {
            continue;
        }
        did = true;
        let dot = in_pattern && at == 1 && parts.get(at + 1).is_some_and(|p| p == "**");
        parts.splice(at - 1..=at, dot.then(|| ".".to_owned()));
        if parts.is_empty() {
            parts.push(String::new());
        }
        from = at.saturating_sub(1);
    }
    did
}

/// `levelTwoFileOptimize`
fn plain_file(mut parts: PathParts, windows: bool) -> PathParts {
    while drop_dots(&mut parts) | drop_parents(&mut parts, false, windows) {}
    if parts.is_empty() {
        parts.push(String::new());
    }
    parts
}

/// `firstPhasePreProcess`
fn first_phase(lists: &mut Vec<PathParts>, windows: bool) -> Made<()> {
    let mut did = true;
    while take(&mut did) {
        let mut at = 0;
        while at < lists.len() {
            if lists.len() > MOST {
                return Err(TooBig);
            }
            let mut parts = take(&mut lists[at]);
            let mut from = 0;
            while let Some(stars) = (from..parts.len()).find(|i| parts[*i] == "**") {
                from = stars + 1;
                while parts.get(stars + 1).is_some_and(|p| p == "**") {
                    parts.remove(stars + 1);
                }
                // (`**/../p/q` ─► `../p/q` and `**/p/q`)
                let is_name = |i: usize| {
                    let part = parts.get(i).map_or("", String::as_str);
                    !matches!(part, "" | "." | "..")
                };
                let is_up = parts.get(stars + 1).is_some_and(|p| p == "..");
                if !is_up || !is_name(stars + 2) || !is_name(stars + 3) {
                    continue;
                }
                did = true;
                parts.remove(stars);
                let mut other = parts.clone();
                other[stars] = "**".to_owned();
                lists.push(other);
                from = stars;
            }
            did |= drop_dots(&mut parts);
            did |= drop_parents(&mut parts, true, windows);
            lists[at] = parts;
            at += 1;
        }
    }
    Ok(())
}

/// `secondPhasePreProcess`: `a/*` and `a/b` are `a/*`.
fn second_phase(lists: &mut Vec<PathParts>) {
    for i in 0..lists.len() {
        for j in i + 1..lists.len() {
            if let Some(both) = both(&lists[i], &lists[j]) {
                lists[i] = Vec::new();
                lists[j] = both;
                break;
            }
        }
    }
    lists.retain(|parts| !parts.is_empty());
}

/// `partsMatch`: one list for `a` and `b`, if one has all that the other one has.
fn both(a: &PathParts, b: &PathParts) -> Option<PathParts> {
    let is = |list: &PathParts, i: usize, text: &str| list.get(i).is_some_and(|p| p == text);
    // (a `*` takes this part in)
    let taken = |p: &str| !p.is_empty() && !p.starts_with('.') && p != "**";
    let (mut ai, mut bi, mut which) = (0, 0, None);
    let mut out = Vec::new();
    while let (Some(x), Some(y)) = (a.get(ai), b.get(bi)) {
        if x == y {
            out.push(x.clone());
            ai += 1;
            bi += 1;
        } else if x == "**" && is(a, ai + 1, y) {
            out.push(x.clone());
            ai += 1;
        } else if y == "**" && is(b, bi + 1, x) {
            out.push(y.clone());
            bi += 1;
        } else {
            let (star, side) = match (x.as_str(), y.as_str()) {
                ("*", y) if taken(y) => (x, 'a'),
                (x, "*") if taken(x) => (y, 'b'),
                _ => return None,
            };
            if which.is_some_and(|w| w != side) {
                return None;
            }
            which = Some(side);
            out.push(star.clone());
            ai += 1;
            bi += 1;
        }
    }
    (a.len() == b.len()).then_some(out)
}

// ---- one part: the text of its RegExp ------------------------------------------------------------

/// `regExpEscape`
fn escape(out: &mut String, c: char) {
    if matches!(
        c,
        '-' | '['
            | ']'
            | '{'
            | '}'
            | '('
            | ')'
            | '*'
            | '+'
            | '?'
            | '.'
            | ','
            | '\\'
            | '^'
            | '$'
            | '|'
            | '#'
    ) || c == '\u{feff}'
        || c.is_whitespace() && c != '\u{85}'
    {
        out.push('\\');
    }
    out.push(c);
}

/// The classes of POSIX: the name, the class of the RegExp, the flag `u`, and whether it is what the class is not.
const POSIX: [(&str, &str, bool, bool); 14] = [
    ("[:alnum:]", r"\p{L}\p{Nl}\p{Nd}", true, false),
    ("[:alpha:]", r"\p{L}\p{Nl}", true, false),
    ("[:ascii:]", r"\x00-\x7f", false, false),
    ("[:blank:]", r"\p{Zs}\t", true, false),
    ("[:cntrl:]", r"\p{Cc}", true, false),
    ("[:digit:]", r"\p{Nd}", true, false),
    ("[:graph:]", r"\p{Z}\p{C}", true, true),
    ("[:lower:]", r"\p{Ll}", true, false),
    ("[:print:]", r"\p{C}", true, false),
    ("[:punct:]", r"\p{P}", true, false),
    ("[:space:]", r"\p{Z}\t\r\n\v\f", true, false),
    ("[:upper:]", r"\p{Lu}", true, false),
    ("[:word:]", r"\p{L}\p{Nl}\p{Nd}\p{Pc}", true, false),
    ("[:xdigit:]", "A-Fa-f0-9", false, false),
];

struct Class {
    source: String,
    unicode: bool,
    /// How many characters of the pattern it has.
    size: usize,
    magic: bool,
}

/// `parseClass` for the `[` at the start of `glob`; `None`: it has no end, so it is a text.
fn class(glob: &[char]) -> Option<Class> {
    let never = || {
        Some(Class {
            source: "$.".to_owned(),
            unicode: false,
            size: glob.len(),
            magic: true,
        })
    };
    let at = |i: usize| glob.get(i).copied();
    let put = |out: &mut String, c: char| {
        if matches!(c, '[' | ']' | '\\' | '-') {
            out.push('\\');
        }
        out.push(c);
    };
    let (mut ranges, mut negs, mut count, mut single) = (String::new(), String::new(), 0, None);
    let (mut unicode, mut start) = (false, None);
    let mut i = 1;
    let negate = matches!(at(1), Some('!' | '^'));
    if negate {
        i += 1;
    }
    let first = i;
    'all: loop {
        let c = at(i)?;
        if c == ']' && i > first {
            break;
        }
        if c == '[' && at(i + 1) == Some(':') {
            for (name, source, u, not) in POSIX {
                if name
                    .chars()
                    .eq(glob.iter().skip(i).take(name.len()).copied())
                {
                    // (`[a-[:digit:]]`)
                    if start.is_some() {
                        return never();
                    }
                    i += name.len();
                    let to = if not { &mut negs } else { &mut ranges };
                    to.push_str(source);
                    count += usize::from(!not);
                    single = None;
                    unicode |= u;
                    continue 'all;
                }
            }
        }
        if let Some(from) = take(&mut start) {
            if c > from {
                put(&mut ranges, from);
                ranges.push('-');
                put(&mut ranges, c);
                count += 1;
                single = None;
            } else if c == from {
                put(&mut ranges, c);
                count += 1;
                single = Some(c);
            }
            i += 1;
            continue;
        }
        if at(i + 1) == Some('-') && at(i + 2) == Some(']') {
            put(&mut ranges, c);
            put(&mut ranges, '-');
            count += 1;
            single = None;
            i += 2;
            continue;
        }
        if at(i + 1) == Some('-') {
            start = Some(c);
            i += 2;
            continue;
        }
        put(&mut ranges, c);
        count += 1;
        single = Some(c);
        i += 1;
    }
    let size = i + 1;
    if ranges.is_empty() && negs.is_empty() {
        return never();
    }
    // (/^\\?.$/ : one character, no end of a line)
    let is_plain =
        |c: char| c.len_utf16() == 1 && !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    if let (Some(c), 1, true, false) = (
        single.filter(|c| is_plain(*c)),
        count,
        negs.is_empty(),
        negate,
    ) {
        let mut source = String::new();
        escape(&mut source, c);
        return Some(Class {
            source,
            unicode: false,
            size,
            magic: false,
        });
    }
    let yes = format!("[{}{ranges}]", if negate { "^" } else { "" });
    let no = format!("[{}{negs}]", if negate { "" } else { "^" });
    let source = match (ranges.is_empty(), negs.is_empty()) {
        (false, false) => format!("({yes}|{no})"),
        (false, true) => yes,
        _ => no,
    };
    Some(Class {
        source,
        unicode,
        size,
        magic: true,
    })
}

#[derive(Clone)]
enum Part {
    Text(String),
    Node(usize),
}

/// A node of the tree of a part: a list, or a group `!(a|b)` whose parts are its lists.
#[derive(Default)]
struct Node {
    /// `!`, `?`, `+`, `*` or `@` of a group.
    kind: Option<char>,
    parts: Vec<Part>,
    parent: Option<usize>,
    /// The place among the parts of its parent when it was made.
    index: usize,
    /// `!()`
    empty: bool,
    magic: Option<bool>,
    text: Option<String>,
}

/// minimatch's `AST`. The root is node 0.
struct Tree {
    nodes: Vec<Node>,
    negs: Vec<usize>,
    filled: bool,
    /// What is left of the work that a pattern can ask for.
    left: usize,
    unicode: bool,
}

const NO_DOTS: &str = r"(?!(?:^|/)\.\.?(?:$|/))";
const NO_DOT: &str = r"(?!\.)";
const ANY: &str = "[^/]";

/// The groups that can be parts of a group `a`, and what the two are then: `*(a|+(b))` is `*(a|b)`.
fn adopts(kind: Option<char>, c: char) -> bool {
    matches!(
        (kind, c),
        (Some('!' | '@' | '?' | '*' | '+'), '@')
            | (Some('?' | '*'), '?')
            | (Some('*' | '+'), '+')
            | (Some('*'), '*')
    )
}

fn adopts_with_space(kind: Option<char>, c: char) -> bool {
    matches!((kind, c), (Some('!' | '@' | '+'), '?') | (Some('+'), '*'))
}

fn adopts_any(kind: Option<char>, c: char) -> bool {
    matches!(
        (kind, c),
        (Some('!' | '?' | '@' | '*' | '+'), '?' | '@') | (Some('*' | '+'), '*' | '+')
    )
}

fn usurps(kind: Option<char>, c: char) -> Option<char> {
    match (kind?, c) {
        ('!', '!') => Some('@'),
        ('?', '*' | '+') | ('+', '?' | '*') => Some('*'),
        ('@', c) => Some(c),
        _ => None,
    }
}

impl Tree {
    fn of(pattern: &[char]) -> Made<Tree> {
        let mut tree = Tree {
            nodes: vec![Node::default()],
            negs: Vec::new(),
            filled: false,
            left: 1 << 20,
            unicode: false,
        };
        tree.parse(pattern, 0, 0, 0, 0)?;
        Ok(tree)
    }

    fn work(&mut self, n: usize) -> Made<()> {
        self.left = self.left.checked_sub(n).ok_or(TooBig)?;
        Ok(())
    }

    fn make(&mut self, kind: Option<char>, parent: usize) -> Made<usize> {
        self.work(1)?;
        let id = self.nodes.len();
        if kind == Some('!') && !self.filled {
            self.negs.push(id);
        }
        self.nodes.push(Node {
            kind,
            parent: Some(parent),
            index: self.nodes[parent].parts.len(),
            magic: kind.map(|_| true),
            ..Node::default()
        });
        Ok(id)
    }

    fn push_text(&mut self, id: usize, text: &mut String) {
        if !text.is_empty() {
            self.nodes[id].parts.push(Part::Text(take(text)));
        }
    }

    /// `#parseAST`: the end of what it has read.
    fn parse(
        &mut self,
        s: &[char],
        ast: usize,
        pos: usize,
        depth: usize,
        stack: usize,
    ) -> Made<usize> {
        const MAX_DEPTH: usize = 2;
        if stack > DEEPEST {
            return Err(TooBig);
        }
        let kind = self.nodes[ast].kind;
        let is_group = kind.is_some();
        let mut i = pos + usize::from(is_group);
        let mut part = match is_group {
            true => self.make(None, ast)?,
            false => ast,
        };
        let mut parts = Vec::new();
        let mut acc = String::new();
        // (the place of an open `[`)
        let (mut brace, mut negated) = (None, false);
        while let Some(&c) = s.get(i) {
            i += 1;
            if let Some(start) = brace {
                if i == start + 1 {
                    negated |= matches!(c, '^' | '!');
                } else if c == ']' && !(i == start + 2 && negated) {
                    brace = None;
                }
                acc.push(c);
                continue;
            }
            if c == '[' {
                (brace, negated) = (Some(i), false);
                acc.push(c);
                continue;
            }
            let adopted = is_group && adopts_any(kind, c);
            if matches!(c, '!' | '?' | '+' | '*' | '@')
                && s.get(i) == Some(&'(')
                && (depth <= MAX_DEPTH || adopted)
            {
                self.push_text(part, &mut acc);
                let group = self.make(Some(c), part)?;
                if is_group {
                    self.nodes[part].parts.push(Part::Node(group));
                }
                i = self.parse(s, group, i, depth + usize::from(!adopted), stack + 1)?;
                if !is_group {
                    self.nodes[part].parts.push(Part::Node(group));
                }
                continue;
            }
            if is_group && c == '|' {
                self.push_text(part, &mut acc);
                parts.push(Part::Node(part));
                part = self.make(None, ast)?;
                continue;
            }
            if is_group && c == ')' {
                self.nodes[ast].empty = acc.is_empty() && self.nodes[ast].parts.is_empty();
                self.push_text(part, &mut acc);
                parts.push(Part::Node(part));
                self.nodes[ast].parts = parts;
                return Ok(i);
            }
            acc.push(c);
        }
        if is_group {
            // (no end: it is a text)
            let text = s.get(pos - 1..).unwrap_or_default().iter().collect();
            let node = &mut self.nodes[ast];
            node.kind = None;
            node.magic = None;
            node.parts = vec![Part::Text(text)];
        } else {
            self.push_text(part, &mut acc);
        }
        Ok(i)
    }

    /// `toString`
    fn text(&mut self, id: usize) -> Made<String> {
        if let Some(text) = &self.nodes[id].text {
            return Ok(text.clone());
        }
        let kind = self.nodes[id].kind;
        let mut out = String::new();
        if let Some(kind) = kind {
            out.push(kind);
            out.push('(');
        }
        for (i, part) in self.nodes[id].parts.clone().into_iter().enumerate() {
            if i > 0 && kind.is_some() {
                out.push('|');
            }
            match part {
                Part::Text(text) => out.push_str(&text),
                Part::Node(node) => out.push_str(&self.text(node)?),
            }
        }
        if kind.is_some() {
            out.push(')');
        }
        self.work(out.len())?;
        self.nodes[id].text = Some(out.clone());
        Ok(out)
    }

    /// The group that is the one part of the list `child`.
    fn only_group(&self, child: usize) -> Option<(usize, char)> {
        let node = &self.nodes[child];
        match (&node.kind, &node.parts[..]) {
            (None, [Part::Node(group)]) => Some((*group, self.nodes[*group].kind?)),
            _ => None,
        }
    }

    /// `#flatten`: a group in a group that says the same is one group.
    fn flatten(&mut self, id: usize) -> Made<()> {
        self.work(1)?;
        if self.nodes[id].kind.is_none() {
            for part in self.nodes[id].parts.clone() {
                if let Part::Node(node) = part {
                    self.flatten(node)?;
                }
            }
            self.nodes[id].text = None;
            return Ok(());
        }
        for _ in 0..10 {
            let (mut done, mut i) = (true, 0);
            while let Some(part) = self.nodes[id].parts.get(i).cloned() {
                if let Part::Node(child) = part {
                    self.flatten(child)?;
                    let kind = self.nodes[id].kind;
                    if let Some((group, c)) = self.only_group(child) {
                        let with_space = adopts_with_space(kind, c);
                        if adopts(kind, c) || with_space {
                            done = false;
                            if with_space {
                                let blank = self.make(None, group)?;
                                self.nodes[blank].parts.push(Part::Text(String::new()));
                                self.nodes[group].parts.push(Part::Node(blank));
                            }
                            let parts = self.adopted(group, id);
                            self.nodes[id].parts.splice(i..=i, parts);
                        } else if let (1, Some(kind)) =
                            (self.nodes[id].parts.len(), usurps(kind, c))
                        {
                            done = false;
                            let parts = self.adopted(group, id);
                            let node = &mut self.nodes[id];
                            node.parts = parts;
                            node.kind = Some(kind);
                            node.empty = false;
                        }
                    }
                }
                i += 1;
            }
            if done {
                break;
            }
        }
        self.nodes[id].text = None;
        Ok(())
    }

    /// The parts of `group`, whose parent is `id` now.
    fn adopted(&mut self, group: usize, id: usize) -> Vec<Part> {
        let parts = self.nodes[group].parts.clone();
        for part in &parts {
            if let Part::Node(node) = part {
                self.nodes[*node].parent = Some(id);
            }
        }
        parts
    }

    /// `#fillNegs`: what stands behind a `!(..)` is a part of what it must not be.
    fn fill_negs(&mut self) -> Made<()> {
        self.text(0)?;
        self.filled = true;
        while let Some(neg) = self.negs.pop() {
            if self.nodes[neg].kind != Some('!') {
                continue;
            }
            let mut p = neg;
            while let Some(above) = self.nodes[p].parent {
                let mut i = self.nodes[p].index + 1;
                while self.nodes[above].kind.is_none() && i < self.nodes[above].parts.len() {
                    let part = self.nodes[above].parts[i].clone();
                    for list in self.nodes[neg].parts.clone() {
                        if let Part::Node(list) = list {
                            self.copy_in(list, &part)?;
                        }
                    }
                    i += 1;
                }
                p = above;
            }
        }
        Ok(())
    }

    fn copy_in(&mut self, to: usize, part: &Part) -> Made<()> {
        self.work(1)?;
        match part {
            Part::Text(text) if text.is_empty() => {}
            Part::Text(_) => self.nodes[to].parts.push(part.clone()),
            Part::Node(node) => {
                let copy = self.make(self.nodes[*node].kind, to)?;
                for part in self.nodes[*node].parts.clone() {
                    self.copy_in(copy, &part)?;
                }
                self.nodes[to].parts.push(Part::Node(copy));
            }
        }
        Ok(())
    }

    fn is_start(&self, id: usize) -> bool {
        let node = &self.nodes[id];
        let Some(parent) = node.parent else {
            return true;
        };
        let is_neg =
            |part: &Part| matches!(part, Part::Node(n) if self.nodes[*n].kind == Some('!'));
        self.is_start(parent) && self.nodes[parent].parts.iter().take(node.index).all(is_neg)
    }

    fn is_end(&self, id: usize) -> bool {
        let node = &self.nodes[id];
        let Some(parent) = node.parent else {
            return true;
        };
        if self.nodes[parent].kind == Some('!') {
            return true;
        }
        self.is_end(parent)
            && (node.kind.is_none() || node.index + 1 == self.nodes[parent].parts.len())
    }

    /// `toRegExpSource`
    fn source(&mut self, id: usize, dots: Option<bool>) -> Made<String> {
        self.work(1)?;
        let dot = dots == Some(true);
        let (is_start, is_end) = (self.is_start(id), self.is_end(id));
        let Some(kind) = self.nodes[id].kind else {
            let parts = self.nodes[id].parts.clone();
            let is_text = parts.iter().all(|p| matches!(p, Part::Text(_)));
            let mut out = String::new();
            for part in &parts {
                match part {
                    Part::Text(text) => {
                        let magic = self.glob(&mut out, text, is_start && is_end && is_text);
                        let node = &mut self.nodes[id];
                        node.magic = Some(node.magic == Some(true) || magic);
                    }
                    Part::Node(node) => {
                        out.push_str(&self.source(*node, dots)?);
                        let magic = self.nodes[*node].magic == Some(true);
                        let node = &mut self.nodes[id];
                        node.magic = Some(node.magic == Some(true) || magic);
                    }
                }
            }
            let mut start = "";
            if is_start && let Some(Part::Text(first)) = parts.first() {
                let is_dots = parts.len() == 1 && matches!(first.as_str(), "." | "..");
                let can = |s: Option<&str>| s.is_some_and(|s| s.starts_with(['[', '.']));
                if !is_dots {
                    if (dot && can(Some(&out)))
                        || can(out.strip_prefix(r"\."))
                        || can(out.strip_prefix(r"\.\."))
                    {
                        start = NO_DOTS;
                    } else if !dot && can(Some(&out)) {
                        start = NO_DOT;
                    }
                }
            }
            let parent = self.nodes[id].parent;
            let in_neg = parent.is_some_and(|p| self.nodes[p].kind == Some('!'));
            let end = if is_end && self.filled && in_neg {
                r"(?:$|\/)"
            } else {
                ""
            };
            let out = [start, &out, end].concat();
            self.work(out.len())?;
            return Ok(out);
        };
        let mut body = self.lists(id, dot, is_start && is_end)?;
        if is_start && is_end && body.is_empty() && kind != '!' {
            // (`@()`: a text)
            let text = self.text(id)?;
            let node = &mut self.nodes[id];
            node.parts = vec![Part::Text(text.clone())];
            node.kind = None;
            node.magic = None;
            return Ok(text);
        }
        let mut rest = String::new();
        if matches!(kind, '*' | '+') && !dot {
            rest = self.lists(id, true, is_start && is_end)?;
            if rest == body {
                rest.clear();
            }
        }
        if !rest.is_empty() {
            body = format!("(?:{body})(?:{rest})*?");
        }
        let no_dot = if is_start && !dot { NO_DOT } else { "" };
        let out = match kind {
            '!' if self.nodes[id].empty => format!("{no_dot}{ANY}+?"),
            '!' => format!("(?:(?!(?:{body})){no_dot}{ANY}*?)"),
            '@' => format!("(?:{body})"),
            '+' if !rest.is_empty() => format!("(?:{body})"),
            '*' if !rest.is_empty() => format!("(?:{body})?"),
            kind => format!("(?:{body}){kind}"),
        };
        self.work(out.len())?;
        Ok(out)
    }

    /// `#partsToRegExp`
    fn lists(&mut self, id: usize, dots: bool, whole: bool) -> Made<String> {
        let mut out: Vec<String> = Vec::new();
        for part in self.nodes[id].parts.clone() {
            if let Part::Node(node) = part {
                out.push(self.source(node, Some(dots))?);
            }
        }
        out.retain(|s| !whole || !s.is_empty());
        Ok(out.join("|"))
    }

    /// `#parseGlob`: a text with `*`, `?` and `[..]`; true if it has one of them.
    fn glob(&mut self, out: &mut String, text: &str, no_empty: bool) -> bool {
        let glob: Vec<char> = text.chars().collect();
        let only_stars = no_empty && glob.iter().all(|c| *c == '*');
        let (mut magic, mut i, mut in_star) = (false, 0, false);
        while let Some(&c) = glob.get(i) {
            i += 1;
            let was_star = std::mem::replace(&mut in_star, c == '*');
            match c {
                '*' if was_star => {}
                '*' => {
                    out.push_str(ANY);
                    out.push_str(if only_stars { "+?" } else { "*?" });
                    magic = true;
                }
                '?' => {
                    out.push_str(ANY);
                    magic = true;
                }
                '[' if let Some(class) = glob.get(i - 1..).and_then(class) => {
                    out.push_str(&class.source);
                    self.unicode |= class.unicode;
                    magic |= class.magic;
                    i += class.size - 1;
                }
                c => escape(out, c),
            }
        }
        magic
    }
}

/// What a user of the patterns wants.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Rules {
    /// The names are those of Windows.
    pub(super) windows: bool,
    /// `nocaseMagicOnly`: a part with no `*` or the like is a text, also where `a` and `A` are one name.
    pub(super) magic_only: bool,
    /// `matchBase`: a pattern with no `/` is for the last name of a path.
    pub(super) base: bool,
}

impl Rules {
    /// node's `createMatcher(pattern)`
    pub(super) const USUAL: Rules = Rules {
        windows: cfg!(windows),
        magic_only: true,
        base: false,
    };
    /// Those of the option `ignore` of `fs.watch`.
    pub(super) const IGNORE: Rules = Rules {
        magic_only: false,
        base: true,
        ..Rules::USUAL
    };
}

/// One part of a list.
#[derive(Debug, PartialEq)]
enum Piece {
    Text(String),
    Stars,
    Usual(Usual),
    /// Its number in the record of the RegExps, and its text in the pattern.
    RegExp(u64, String),
}

/// The forms that minimatch tests with no RegExp.
#[derive(Debug, PartialEq)]
enum Usual {
    /// `*`
    Star,
    /// `*.js`
    Ends(String),
    /// `??.js`: how many units of UTF-16 the name has, and its end
    Units(usize, String),
    /// `*.*`
    HasDot,
    /// `.*`
    Hidden,
}

impl Usual {
    fn of(part: &str) -> Option<Usual> {
        let is_plain = |s: &str| !s.contains(['+', '@', '!', '?', '*', '[', '(']);
        let rest = part.trim_start_matches('*');
        if rest.len() < part.len() {
            return match rest {
                "" => Some(Usual::Star),
                end if is_plain(end) => Some(Usual::Ends(end.to_owned())),
                _ => {
                    let stars = rest.strip_prefix('.')?;
                    (!stars.is_empty() && stars.bytes().all(|b| b == b'*')).then_some(Usual::HasDot)
                }
            };
        }
        let rest = part.trim_start_matches('?');
        if rest.len() < part.len() {
            let units = part.encode_utf16().count();
            return is_plain(rest).then(|| Usual::Units(units, rest.to_owned()));
        }
        let stars = part.strip_prefix('.')?;
        (!stars.is_empty() && stars.bytes().all(|b| b == b'*')).then_some(Usual::Hidden)
    }

    fn hits(&self, name: &str) -> bool {
        match self {
            Usual::Star => !name.is_empty() && !is_hidden(name),
            Usual::Ends(end) => !is_hidden(name) && ends(name, end),
            Usual::Units(units, end) => {
                !is_hidden(name) && name.encode_utf16().count() == *units && ends(name, end)
            }
            Usual::HasDot => !is_hidden(name) && name.contains('.'),
            Usual::Hidden => is_hidden(name) && !matches!(name, "." | ".."),
        }
    }
}

/// `name.endsWith(end)`, with no difference between `a` and `A` if the system has none.
fn ends(name: &str, end: &str) -> bool {
    if !NOCASE {
        return name.ends_with(end);
    }
    if name.is_ascii() && end.is_ascii() {
        let from = name.len().checked_sub(end.len());
        return from.is_some_and(|from| name[from..].eq_ignore_ascii_case(end));
    }
    name.to_lowercase().ends_with(&end.to_lowercase())
}

/// A part before its RegExp is made: the source and the flags.
enum Form {
    Ready(Piece),
    RegExp(String, &'static str, String),
}

/// `parse`, with `AST.toMMPattern`
fn form(part: &str, rules: Rules) -> Made<Form> {
    if part == "**" {
        return Ok(Form::Ready(Piece::Stars));
    }
    if part.is_empty() {
        return Ok(Form::Ready(Piece::Text(String::new())));
    }
    if let Some(usual) = Usual::of(part) {
        return Ok(Form::Ready(Piece::Usual(usual)));
    }
    let pattern: Vec<char> = part.chars().collect();
    let mut tree = Tree::of(&pattern)?;
    let glob = tree.text(0)?;
    tree.flatten(0)?;
    tree.fill_negs()?;
    let source = tree.source(0, None)?;
    let is_magic = tree.nodes[0].magic == Some(true)
        || NOCASE && !rules.magic_only && glob.to_uppercase() != glob.to_lowercase();
    if !is_magic {
        // (`unescape(source)`: the text again)
        let mut text = String::new();
        let mut chars = source.chars();
        while let Some(c) = chars.next() {
            text.push(if c == '\\' {
                chars.next().unwrap_or(c)
            } else {
                c
            });
        }
        return Ok(Form::Ready(Piece::Text(text)));
    }
    let flags = match (NOCASE, tree.unicode) {
        (true, true) => "iu",
        (true, false) => "i",
        (false, true) => "u",
        (false, false) => "",
    };
    Ok(Form::RegExp(format!("^{source}$"), flags, part.to_owned()))
}

/// The lists of a pattern.
fn forms(pattern: &str, rules: Rules) -> Made<Vec<Vec<Form>>> {
    let pattern = pattern.replace('\\', "/");
    let windows = rules.windows;
    let texts = braces(&pattern)?;
    let mut lists: Vec<PathParts> = texts.iter().map(|s| split(s, windows)).collect();
    first_phase(&mut lists, windows)?;
    second_phase(&mut lists);
    lists
        .iter()
        .map(|parts| {
            let texts = if windows && NOCASE {
                root_len(parts)
            } else {
                0
            };
            let form = |(i, part): (usize, &String)| match i < texts {
                true => Ok(Form::Ready(Piece::Text(part.clone()))),
                false => form(part, rules),
            };
            parts.iter().enumerate().map(form).collect()
        })
        .collect()
}

/// `windowsNoMagicRoot`: how many parts at the start are a drive, or a server and its folder.
fn root_len(parts: &PathParts) -> usize {
    let part = |i: usize| parts.get(i).map_or("", String::as_str);
    let is_drive = matches!(part(0).as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if is_drive {
        return 1;
    }
    // (`globMagic`)
    let is_plain = |s: &str| {
        let group = s
            .find(['+', '@', '!'])
            .is_some_and(|at| s[at + 1..].starts_with('('));
        !s.contains(['?', '*', '[', ']']) && !group
    };
    let is_server = parts.len() > 2 && part(0).is_empty() && part(1).is_empty();
    let has_root = is_server && (part(2) == "?" || is_plain(part(2))) && is_plain(part(3));
    if has_root { parts.len().min(4) } else { 0 }
}

// ---- in the VM -----------------------------------------------------------------------------------

/// The compiled form of a pattern.
pub(super) struct Compiled {
    rules: Rules,
    lists: Vec<Rc<[Piece]>>,
    /// The pattern is the empty text: only the empty name has it.
    is_empty: bool,
}

/// Compiles `pattern`. Its RegExps come behind those of the record `exps`.
pub(super) fn compile<'s>(
    cx: &mut Cx<'s>,
    pattern: &str,
    rules: Rules,
    exps: Local<'s, JsArray>,
) -> JsResult<Compiled> {
    if pattern.encode_utf16().count() > LONGEST {
        return Err(cx.throw_type_error("pattern is too long"));
    }
    let mut out = Compiled {
        rules,
        lists: Vec::new(),
        is_empty: pattern.is_empty(),
    };
    if out.is_empty {
        return Ok(out);
    }
    let Ok(lists) = forms(pattern, rules) else {
        let msg = "Maximum call stack size exceeded";
        return Err(cx.throw_error(ErrorKind::RangeError, msg));
    };
    let mut count = cx.get(exps, "length")?.as_number().unwrap_or(0.0) as u64;
    for list in lists {
        let mut pieces = Vec::with_capacity(list.len());
        for form in list {
            pieces.push(match form {
                Form::Ready(piece) => piece,
                Form::RegExp(source, flags, part) => {
                    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
                    let (source, flags) = (cx.new_string(&source)?, cx.new_string(flags)?);
                    let exp = cx.regexp_create(proto, source, flags)?;
                    cx.create_data_property_index_or_throw(exps, count, exp)?;
                    count += 1;
                    Piece::RegExp(count - 1, part)
                }
            });
        }
        out.lists.push(pieces.into());
    }
    Ok(out)
}

impl Piece {
    /// True if `name` is what this part wants. (`**` is not for one name: [`match_list`], and the walk.)
    fn hits<'s>(&self, cx: &mut Cx<'s>, exps: Local<'s, JsArray>, name: &str) -> JsResult<bool> {
        Ok(match self {
            Piece::Text(text) => text == name,
            Piece::Stars => true,
            Piece::Usual(usual) => usual.hits(name),
            Piece::RegExp(at, _) => {
                let exp = cx.dense_element(exps, *at).unwrap_or(Local::undefined());
                let name = cx.new_string(name)?;
                cx.regexp_exec(exp, name, 0)?.is_some()
            }
        })
    }
}

/// The most patterns that are kept (`kGlobPatternCacheLimit`: one less stays there).
const KEPT: usize = 249;
/// The record of their RegExps in `K.mods`.
const EXPS: &str = "ep9:glob";

/// A pattern and how it is read.
type Pattern = (Rules, Rc<str>);

/// The patterns of `path.matchesGlob` and of the watchers: a new one takes the place of the oldest.
#[derive(Default)]
pub(crate) struct Cache {
    at: RefCell<HashMap<Pattern, usize>>,
    list: RefCell<Vec<(Pattern, Rc<Compiled>)>>,
    next: std::cell::Cell<usize>,
}

/// The compiled form of `pattern` and its RegExps, from the cache or made now.
pub(super) fn cached<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    pattern: &str,
    rules: Rules,
) -> JsResult<(Rc<Compiled>, Local<'s, JsArray>)> {
    let all = match keep::mods_get(cx, k, EXPS)?.and_then(|v| v.as_array()) {
        Some(all) => all,
        None => {
            let all = cx.new_record(&[]);
            keep::mods_set(cx, k, EXPS, all.into())?;
            all
        }
    };
    let rt = shared(cx)?;
    let key: Pattern = (rules, pattern.into());
    let at = rt.globs.cache.at.borrow().get(&key).copied();
    if let Some(at) = at
        && let Some((_, compiled)) = rt.globs.cache.list.borrow().get(at)
        && let Some(exps) = cx.dense_element(all, at as u64).and_then(|v| v.as_array())
    {
        return Ok((Rc::clone(compiled), exps));
    }
    let exps = cx.new_record(&[]);
    let compiled = Rc::new(compile(cx, pattern, rules, exps)?);
    let cache = &rt.globs.cache;
    let at = cache.next.get();
    cx.create_data_property_index_or_throw(all, at as u64, exps)?;
    cache.next.set((at + 1) % KEPT);
    let entry = (key.clone(), Rc::clone(&compiled));
    let mut list = cache.list.borrow_mut();
    let old = match list.get_mut(at) {
        Some(place) => Some(std::mem::replace(place, entry).0),
        None => {
            list.push(entry);
            None
        }
    };
    let mut places = cache.at.borrow_mut();
    if let Some(old) = old {
        places.remove(&old);
    }
    places.insert(key, at);
    Ok((compiled, exps))
}

/// `path.matchesGlob(path, pattern)`, by the rules of Windows or of the other systems.
pub(crate) fn matches_path<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    path: &str,
    pattern: &str,
    windows: bool,
) -> JsResult<bool> {
    let rules = Rules {
        windows,
        ..Rules::USUAL
    };
    let (compiled, exps) = cached(cx, k, pattern, rules)?;
    matches(cx, &compiled, exps, path)
}

/// A list of a compiled pattern, or some parts of it.
#[derive(Clone, Copy)]
struct GlobParts<'s, 'a> {
    parts: &'a [Piece],
    exps: Local<'s, JsArray>,
    windows: bool,
}

impl<'s> GlobParts<'s, '_> {
    fn len(&self) -> usize {
        self.parts.len()
    }

    /// `#matchOne`: `file` from its part `at` on, against the whole list.
    fn matches(&self, cx: &mut Cx<'s>, file: &[String], at: usize) -> JsResult<bool> {
        let file = file.get(at..).unwrap_or_default();
        for (part, name) in self.parts.iter().zip(file) {
            let is_drives = self.windows
                && is_drive(name)
                && matches!(part, Piece::Text(text) if text.eq_ignore_ascii_case(name));
            if !is_drives && !part.hits(cx, self.exps, name)? {
                return Ok(false);
            }
        }
        Ok(match file.get(self.len()..) {
            // (`a/` for the pattern `a`)
            Some([]) => true,
            Some([last]) => last.is_empty(),
            _ => false,
        })
    }
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// `minimatch.match(name)`. `exps`: the record of the RegExps.
pub(super) fn matches<'s>(
    cx: &mut Cx<'s>,
    compiled: &Compiled,
    exps: Local<'s, JsArray>,
    name: &str,
) -> JsResult<bool> {
    if compiled.is_empty {
        return Ok(name.is_empty());
    }
    let windows = compiled.rules.windows;
    let whole = match windows {
        true => split(&name.replace('\\', "/"), true),
        false => split(name, false),
    };
    let mut last = Vec::new();
    if compiled.rules.base {
        let name = whole.iter().rev().find(|part| !part.is_empty());
        last = plain_file(vec![name.cloned().unwrap_or_default()], windows);
    }
    let whole = plain_file(whole, windows);
    for list in &compiled.lists {
        // (`matchBase`)
        let mut file = if compiled.rules.base && list.len() == 1 {
            &last[..]
        } else {
            &whole[..]
        };
        let mut parts = &list[..];
        if windows {
            // (`//?/C:/a` and `C:/a` are one name)
            let text = |i: usize| match parts.get(i) {
                Some(Piece::Text(text)) => text.as_str(),
                _ => "",
            };
            let name = |i: usize| file.get(i).map_or("", String::as_str);
            let long = [is_long(name), is_long(text)];
            if long != [true, true] {
                if long[0] && is_drive(text(0)) {
                    file = &file[3..];
                } else if long[1] && is_drive(name(0)) {
                    parts = &parts[3..];
                }
            }
        }
        let list = GlobParts {
            parts,
            exps,
            windows,
        };
        if match_list(cx, list, file)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The path starts with `//?/C:`.
fn is_long<'a>(part: impl Fn(usize) -> &'a str) -> bool {
    part(0).is_empty() && part(1).is_empty() && part(2) == "?" && is_drive(part(3))
}

/// `#matchGlobstar`, or `#matchOne` of a list with no `**`
fn match_list<'s>(cx: &mut Cx<'s>, list: GlobParts<'s, '_>, file: &[String]) -> JsResult<bool> {
    // (the parts between the `**`)
    let (mut runs, mut from) = (Vec::new(), 0);
    for (i, part) in list.parts.iter().enumerate() {
        if *part == Piece::Stars {
            runs.push((from, i));
            from = i + 1;
        }
    }
    let run = |(from, to): (usize, usize)| GlobParts {
        parts: &list.parts[from..to],
        ..list
    };
    let Some((head, body)) = runs.split_first() else {
        return list.matches(cx, file, 0);
    };
    let (head, tail) = (run(*head), run((from, list.len())));
    if file.len() < head.len() {
        return Ok(false);
    }
    if head.len() > 0 && !head.matches(cx, file.get(..head.len()).unwrap_or_default(), 0)? {
        return Ok(false);
    }
    let (from, mut end) = (head.len(), file.len());
    if tail.len() > 0 {
        if from + tail.len() > end {
            return Ok(false);
        }
        end -= tail.len();
        if !tail.matches(cx, file, end)? {
            if file.last().is_none_or(|last| !last.is_empty()) || from == end {
                return Ok(false);
            }
            end -= 1;
            if !tail.matches(cx, file, end)? {
                return Ok(false);
            }
        }
    }
    let mut saw = end < file.len();
    if body.is_empty() {
        for name in file.get(from..end).unwrap_or_default() {
            saw = true;
            if is_hidden(name) {
                return Ok(false);
            }
        }
        return Ok(saw);
    }
    // The last place where each run can begin. (minimatch counts the runs from the wrong end: with 3 of them or more
    // it says no to some names that a pattern has.)
    let mut before = vec![0];
    for (from, to) in body {
        before.push(before.last().copied().unwrap_or(0) + to - from);
    }
    before.pop();
    let sections: Vec<Section> = body
        .iter()
        .zip(before.iter().rev())
        .map(|(b, before)| (*b, end.checked_sub(before + b.1 - b.0)))
        .collect();
    Ok(match_sections(cx, list, file, &sections, from, 0, saw)? == Some(true))
}

/// The parts between two `**`, and the last place where they can begin.
type Section = ((usize, usize), Option<usize>);

/// `#matchGlobStarBodySections`: `None` is its null, "no, and no other place can do it"
fn match_sections<'s>(
    cx: &mut Cx<'s>,
    whole: GlobParts<'s, '_>,
    file: &[String],
    sections: &[Section],
    mut at: usize,
    depth: usize,
    mut saw: bool,
) -> JsResult<Option<bool>> {
    /// `maxGlobstarRecursion`
    const DEEPEST: usize = 200;
    let Some((((from, to), after), rest)) = sections.split_first() else {
        for name in file.get(at..).unwrap_or_default() {
            saw = true;
            if is_hidden(name) {
                return Ok(Some(false));
            }
        }
        return Ok(Some(saw));
    };
    let list = GlobParts {
        parts: &whole.parts[*from..*to],
        ..whole
    };
    while after.is_some_and(|after| at <= after) {
        cx.poll_interrupt()?;
        let to = (at + list.len()).min(file.len());
        let part = file.get(..to).unwrap_or_default();
        if depth < DEEPEST && list.matches(cx, part, at)? {
            let sub = match_sections(cx, whole, file, rest, at + list.len(), depth + 1, saw)?;
            if sub != Some(false) {
                return Ok(sub);
            }
        }
        if file.get(at).is_none_or(|name| is_hidden(name)) {
            return Ok(Some(false));
        }
        at += 1;
    }
    Ok(None)
}
