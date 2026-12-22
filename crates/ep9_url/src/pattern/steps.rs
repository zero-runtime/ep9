// ep9 code, not ported from ada-url (lever PU3 of the URL review: a component with no regular expression).

//! The steps of a URLPattern component: what `/users/:id` or `/static/*` does with an input,
//! with no regular expression. ada makes a regex for each component that is not empty, one
//! fixed text or one `*`; here most of the others need none.
//!
//! ```text
//!  /a/:b/c/:d       Text "/a/"  Segment  Text "/c/"  Segment
//!  /static/*        Text "/static/"  Rest
//!  *.example.com    Rest  Text ".example.com"
//!  /users/:id?      Text "/users"  | Text "/"  Segment          (| : the optional end)
//!  /files/:path*    Text "/files"  | Text "/"  Segments
//!
//!  the regular expression of a step, and of the end
//!    Text t    t, escaped            Segment   ([^/]+?)          Rest  (.*)
//!    Segments  ((?:[^/]+?)(?:/(?:[^/]+?))*)                      | ..  (?:..)?$
//! ```
//!
//! **The condition.** [`Steps::of`] takes a part list only when the regular expression has at most
//! one way to match any input. Then the order in which a regex engine tries the ways (lazy,
//! greedy) cannot be seen, and one pass from the left finds the same groups. With `d` the
//! delimiter of the options (`/` in a pathname, `.` in a hostname, none elsewhere):
//!
//! | Rule | Why there is one way |
//! |---|---|
//! | no part is a custom regular expression | its language is the engine's |
//! | after a `Segment` comes the end, a `Text` that starts with `d`, or the last `Text` | a segment holds no `d`, so it ends at the first `d`; before the last text its end is counted from the end of the input |
//! | after a `Rest` comes the end or the last `Text` | the same count from the end |
//! | only the last part has a modifier: `?`, or for a segment behind one `d` also `*` and `+` | the end is there or not: a rest that is not empty needs it, an empty one cannot have it (below) |
//! | before an optional end stands a `Text`, or a `Segment` when the end starts with `d` | as for a `Segment` in the middle |
//! | at most [`MAX_PARTS`] parts and [`MAX_TEXT`] bytes of text | a limit of the engine (captures, program size) refuses a pattern; far below them no pattern is refused |
//!
//! An optional end on an empty rest: its group is undefined also when the end could match the
//! empty string (`(.*)?`), as a quantifier drops an iteration that takes nothing (ECMAScript
//! RepeatMatcher step 2.b).
//!
//! **Ignore case.** A text compares without ASCII case. The engine folds with the simple case
//! folding of Unicode, which gives the same for ASCII. Texts and inputs are ASCII on every path
//! of the crate but the inputs of `UrlPattern::test_components` (the `regex` module docs), where
//! U+212A and U+017F do not match `k` and `s` here.
//!
//! **Checked against the regex.** The unit tests below compare with a small matcher that tries all
//! ways in the order of a regex engine; `crates/ep9_rt/src/web/url_pattern/tests.rs` compares
//! `test` and `exec` with ep9's RegExp engine on random patterns and inputs.

use super::{
    UrlPatternCompileComponentOptions, UrlPatternPart, UrlPatternPartModifier, UrlPatternPartType,
};

/// The most parts of a component with steps.
const MAX_PARTS: usize = 64;

/// The most bytes of text of a component with steps.
const MAX_TEXT: usize = 4096;

/// One step (module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    /// A fixed text, not empty.
    Text(Vec<u8>),
    /// A group of 1 or more bytes up to the delimiter.
    Segment,
    /// A group of 1 or more segments with a delimiter between. The last step.
    Segments,
    /// A group of all bytes that are left (before the last text).
    Rest,
}

/// The steps of a component (module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Steps {
    /// The steps in order. A `Text` never follows a `Text`, but at `end`.
    list: Vec<Step>,
    /// `list[end..]` is the optional end: all of it matches, or none. `list.len()`: there is none.
    end: usize,
    /// The delimiter of the options.
    delimiter: Option<u8>,
    /// Texts compare without case.
    ignore_case: bool,
}

/// `input` without the text `text` at its start.
fn cut_start<'a>(input: &'a [u8], text: &[u8], ignore_case: bool) -> Option<&'a [u8]> {
    if !ignore_case {
        return input.strip_prefix(text);
    }
    let (start, rest) = input.split_at_checked(text.len())?;
    start.eq_ignore_ascii_case(text).then_some(rest)
}

/// `input` without the text `text` at its end.
fn cut_end<'a>(input: &'a [u8], text: &[u8], ignore_case: bool) -> Option<&'a [u8]> {
    if !ignore_case {
        return input.strip_suffix(text);
    }
    let (rest, end) = input.split_at_checked(input.len().checked_sub(text.len())?)?;
    end.eq_ignore_ascii_case(text).then_some(rest)
}

impl Steps {
    /// The steps of a part list, or `None` when the component needs a regex (module docs).
    pub(crate) fn of(
        parts: &[UrlPatternPart],
        options: &UrlPatternCompileComponentOptions,
    ) -> Option<Steps> {
        let text = |p: &UrlPatternPart| p.value.len() + p.prefix.len() + p.suffix.len();
        if parts.len() > MAX_PARTS || parts.iter().map(text).sum::<usize>() > MAX_TEXT {
            return None;
        }
        let mut steps = Steps {
            list: Vec::with_capacity(parts.len() + 1),
            end: usize::MAX,
            delimiter: options.get_delimiter().first().copied(),
            ignore_case: options.ignore_case,
        };
        let (last, before) = parts.split_last()?;
        for part in before {
            if part.modifier != UrlPatternPartModifier::None {
                return None;
            }
            steps.push(part)?;
        }
        match last.modifier {
            UrlPatternPartModifier::None => steps.push(last)?,
            UrlPatternPartModifier::Optional => {
                steps.end = steps.list.len();
                steps.push(last)?;
            }
            UrlPatternPartModifier::ZeroOrMore | UrlPatternPartModifier::OneOrMore => {
                // Only `/:a*` and `/:a+`: the text between two segments is the delimiter alone.
                if last.part_type != UrlPatternPartType::SegmentWildcard
                    || last.prefix.is_empty()
                    || last.prefix != options.get_delimiter()
                    || !last.suffix.is_empty()
                {
                    return None;
                }
                if last.modifier == UrlPatternPartModifier::ZeroOrMore {
                    steps.end = steps.list.len();
                }
                steps.push_text(&last.prefix);
                steps.list.push(Step::Segments);
            }
        }
        steps.end = steps.end.min(steps.list.len());
        steps.has_one_way().then_some(steps)
    }

    /// The steps of one part, but for its modifier. `None`: a regexp part.
    fn push(&mut self, part: &UrlPatternPart) -> Option<()> {
        let group = match part.part_type {
            UrlPatternPartType::FixedText => {
                self.push_text(&part.value);
                return Some(());
            }
            UrlPatternPartType::SegmentWildcard => Step::Segment,
            UrlPatternPartType::FullWildcard => Step::Rest,
            UrlPatternPartType::Regexp => return None,
        };
        self.push_text(&part.prefix);
        self.list.push(group);
        self.push_text(&part.suffix);
        Some(())
    }

    /// A text, joined to a text before it on the same side of `end`.
    fn push_text(&mut self, text: &[u8]) {
        if text.is_empty() {
            return;
        }
        if self.list.len() != self.end
            && let Some(Step::Text(before)) = self.list.last_mut()
        {
            before.extend_from_slice(text);
        } else {
            self.list.push(Step::Text(text.to_vec()));
        }
    }

    /// The rules of the module docs on what follows a group.
    fn has_one_way(&self) -> bool {
        self.list.iter().enumerate().all(|(i, step)| {
            let next = self.list.get(i + 1);
            let at_delimiter = matches!(
                (next, self.delimiter),
                (Some(Step::Text(t)), Some(d)) if t.first() == Some(&d)
            );
            // The last text, on this side of the optional end, with no optional end behind it.
            let before_last_text = matches!(next, Some(Step::Text(_)))
                && i + 2 == self.list.len()
                && (self.end == self.list.len() || self.end <= i);
            match step {
                Step::Text(_) => true,
                Step::Segment => next.is_none() || at_delimiter || before_last_text,
                Step::Segments => next.is_none(),
                Step::Rest => next.is_none() || before_last_text,
            }
        })
    }

    /// Whether `input` matches. `each` gets the value of each group in order, `None` for the group
    /// of an optional end that is not there; for an input that does not match it can get some
    /// values too.
    pub(crate) fn run<'a>(&self, input: &'a [u8], mut each: impl FnMut(Option<&'a [u8]>)) -> bool {
        let (first, end) = self.list.split_at_checked(self.end).unwrap_or_default();
        if end.is_empty() {
            return self.run_all(first, input, &mut each);
        }
        // Before an optional end stand texts, and segments that end at a delimiter or at the end
        // of the input.
        let mut rest = input;
        for step in first {
            let Some(left) = self.run_one(step, rest, &mut each) else {
                return false;
            };
            rest = left;
        }
        if rest.is_empty() {
            end.iter()
                .filter(|step| !matches!(step, Step::Text(_)))
                .for_each(|_| each(None));
            return true;
        }
        self.run_all(end, rest, &mut each)
    }

    /// Whether `steps` match all of `input`.
    fn run_all<'a>(
        &self,
        steps: &[Step],
        input: &'a [u8],
        each: &mut impl FnMut(Option<&'a [u8]>),
    ) -> bool {
        let mut rest = input;
        // A text behind the last group is cut from the end of the input.
        let steps = match steps {
            [steps @ .., group, Step::Text(text)] => {
                // The steps before it are from the left; the text must stand behind them.
                for step in steps {
                    let Some(left) = self.run_one(step, rest, each) else {
                        return false;
                    };
                    rest = left;
                }
                let Some(left) = cut_end(rest, text, self.ignore_case) else {
                    return false;
                };
                rest = left;
                std::slice::from_ref(group)
            }
            steps => steps,
        };
        for step in steps {
            let Some(left) = self.run_one(step, rest, each) else {
                return false;
            };
            rest = left;
        }
        rest.is_empty()
    }

    /// `input` without what `step` takes from its start, or `None` when it takes nothing there.
    fn run_one<'a>(
        &self,
        step: &Step,
        input: &'a [u8],
        each: &mut impl FnMut(Option<&'a [u8]>),
    ) -> Option<&'a [u8]> {
        let segment_len = || {
            self.delimiter
                .and_then(|d| input.iter().position(|&c| c == d))
                .unwrap_or(input.len())
        };
        let len = match step {
            Step::Text(text) => return cut_start(input, text, self.ignore_case),
            Step::Segment => segment_len(),
            Step::Segments => {
                // Each segment has a byte: no delimiter at the start, at the end or in a pair.
                let mut segments = input.split(|&c| Some(c) == self.delimiter);
                if segments.any(<[u8]>::is_empty) {
                    return None;
                }
                input.len()
            }
            Step::Rest => {
                each(Some(input));
                return Some(&[]);
            }
        };
        let (group, rest) = input.split_at_checked(len)?;
        if group.is_empty() {
            return None;
        }
        each(Some(group));
        Some(rest)
    }
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod tests {
    use super::super::component::{
        UrlPatternComponent, UrlPatternComponentType, generate_regular_expression_and_name_list,
    };
    use super::super::parser::parse_pattern_string;
    use super::super::regex::RegexProvider;
    use super::*;
    use crate::error::ParseError;

    type O = UrlPatternCompileComponentOptions;

    /// A part of a regular expression, as `generate_regular_expression_and_name_list` writes them.
    enum Re {
        Text(Vec<u8>),
        /// `[^d]+?`
        Segment(Option<u8>),
        /// `.*`
        All,
        Group(Box<Re>),
        Seq(Vec<Re>),
        /// `?`, `*` and `+` (greedy): the least and the most iterations.
        Repeat(Box<Re>, usize, usize),
    }

    type Groups = Vec<Option<(usize, usize)>>;

    impl Re {
        /// The regular expression of a part list: the forms of
        /// `generate_regular_expression_and_name_list` (its doc has the table).
        fn of(parts: &[UrlPatternPart], options: &O) -> Re {
            type M = UrlPatternPartModifier;
            let repeat = |re: Re, m: M| match m {
                M::None => re,
                M::Optional => Re::Repeat(Box::new(re), 0, 1),
                M::ZeroOrMore => Re::Repeat(Box::new(re), 0, usize::MAX),
                M::OneOrMore => Re::Repeat(Box::new(re), 1, usize::MAX),
            };
            let delimiter = options.get_delimiter().first().copied();
            let one = |p: &UrlPatternPart| match p.part_type {
                UrlPatternPartType::SegmentWildcard => Re::Segment(delimiter),
                UrlPatternPartType::FullWildcard => Re::All,
                _ => panic!("a regexp part"),
            };
            let part = |p: &UrlPatternPart| {
                if p.part_type == UrlPatternPartType::FixedText {
                    return repeat(Re::Text(p.value.clone()), p.modifier);
                }
                let (prefix, suffix) =
                    (|| Re::Text(p.prefix.clone()), || Re::Text(p.suffix.clone()));
                match (p.modifier, p.prefix.is_empty() && p.suffix.is_empty()) {
                    (M::None | M::Optional, true) => {
                        repeat(Re::Group(Box::new(one(p))), p.modifier)
                    }
                    (_, true) => Re::Group(Box::new(repeat(one(p), p.modifier))),
                    (M::None | M::Optional, false) => repeat(
                        Re::Seq(vec![prefix(), Re::Group(Box::new(one(p))), suffix()]),
                        p.modifier,
                    ),
                    (m, false) => {
                        let more = Re::Seq(vec![suffix(), prefix(), one(p)]);
                        let group = Re::Seq(vec![one(p), repeat(more, M::ZeroOrMore)]);
                        let all = Re::Seq(vec![prefix(), Re::Group(Box::new(group)), suffix()]);
                        repeat(
                            all,
                            if m == M::ZeroOrMore {
                                M::Optional
                            } else {
                                M::None
                            },
                        )
                    }
                }
            };
            Re::Seq(parts.iter().map(part).collect())
        }

        fn groups(&self) -> usize {
            match self {
                Re::Group(re) => 1 + re.groups(),
                Re::Seq(all) => all.iter().map(Re::groups).sum(),
                Re::Repeat(re, ..) => re.groups(),
                _ => 0,
            }
        }

        /// All ways in the order of a backtracking engine: `next` gets each end position until it
        /// says true. `first` is the index of the first group of this part.
        fn run(
            &self,
            input: &[u8],
            at: usize,
            first: usize,
            groups: &mut Groups,
            next: &mut dyn FnMut(usize, &mut Groups) -> bool,
        ) -> bool {
            match self {
                Re::Text(t) => input[at..].starts_with(t) && next(at + t.len(), groups),
                Re::Segment(d) => {
                    // Lazy: the shortest one first.
                    let most = input[at..].iter().take_while(|&&c| Some(c) != *d).count();
                    (1..=most).any(|n| next(at + n, groups))
                }
                Re::All => (at..=input.len()).rev().any(|end| next(end, groups)),
                Re::Group(re) => {
                    let old = groups[first];
                    let done = re.run(input, at, first + 1, groups, &mut |end, groups| {
                        let inner = groups[first];
                        groups[first] = Some((at, end));
                        next(end, groups) || {
                            groups[first] = inner;
                            false
                        }
                    });
                    if !done {
                        groups[first] = old;
                    }
                    done
                }
                Re::Seq(all) => match all.split_first() {
                    None => next(at, groups),
                    Some((re, rest)) => {
                        // A run of the rest of the list, with no copy of it.
                        fn seq(
                            rest: &[Re],
                            input: &[u8],
                            at: usize,
                            first: usize,
                            groups: &mut Groups,
                            next: &mut dyn FnMut(usize, &mut Groups) -> bool,
                        ) -> bool {
                            match rest.split_first() {
                                None => next(at, groups),
                                Some((re, rest)) => {
                                    re.run(input, at, first, groups, &mut |at, groups| {
                                        seq(rest, input, at, first + re.groups(), groups, next)
                                    })
                                }
                            }
                        }
                        re.run(input, at, first, groups, &mut |at, groups| {
                            seq(rest, input, at, first + re.groups(), groups, next)
                        })
                    }
                },
                Re::Repeat(re, least, most) => {
                    let more = *most > 0
                        && re.run(input, at, first, groups, &mut |end, groups| {
                            // RepeatMatcher step 2.b: an empty iteration past the least fails.
                            if end == at && *least == 0 {
                                return false;
                            }
                            // The rest of the repeat, as a repeat of its own.
                            Re::repeat_from(
                                re,
                                least.saturating_sub(1),
                                most - 1,
                                input,
                                end,
                                first,
                                groups,
                                next,
                            )
                        });
                    if more {
                        return true;
                    }
                    if *least > 0 {
                        return false;
                    }
                    let old: Groups = groups[first..first + re.groups()].to_vec();
                    groups[first..first + re.groups()].fill(None);
                    let done = next(at, groups);
                    if !done {
                        groups[first..first + old.len()].copy_from_slice(&old);
                    }
                    done
                }
            }
        }

        #[allow(clippy::too_many_arguments, reason = "the state of a match")]
        fn repeat_from(
            re: &Re,
            least: usize,
            most: usize,
            input: &[u8],
            at: usize,
            first: usize,
            groups: &mut Groups,
            next: &mut dyn FnMut(usize, &mut Groups) -> bool,
        ) -> bool {
            let more = most > 0
                && re.run(input, at, first, groups, &mut |end, groups| {
                    (end != at || least > 0)
                        && Re::repeat_from(
                            re,
                            least.saturating_sub(1),
                            most - 1,
                            input,
                            end,
                            first,
                            groups,
                            next,
                        )
                });
            more || (least == 0 && next(at, groups))
        }

        /// The groups of the first way that takes all of `input`.
        fn exec<'a>(&self, input: &'a [u8]) -> Option<Vec<Option<&'a [u8]>>> {
            let mut groups: Groups = vec![None; self.groups()];
            self.run(input, 0, 0, &mut groups, &mut |end, _| end == input.len())
                .then(|| {
                    groups
                        .iter()
                        .map(|g| g.map(|(a, b)| &input[a..b]))
                        .collect()
                })
        }
    }

    fn identity(value: &[u8]) -> Result<Vec<u8>, ParseError> {
        Ok(value.to_vec())
    }

    fn parts(pattern: &str, options: &O) -> Result<Vec<UrlPatternPart>, ParseError> {
        parse_pattern_string(pattern.as_bytes(), options, &mut identity)
    }

    fn exec<'a>(steps: &Steps, input: &'a [u8]) -> Option<Vec<Option<&'a [u8]>>> {
        let mut out = Vec::new();
        steps.run(input, |v| out.push(v)).then_some(out)
    }

    /// The patterns with steps, and the ones that need a regex.
    #[test]
    fn the_condition() {
        let ignore_case = |mut o: O| {
            o.ignore_case = true;
            o
        };
        for (options, yes, no) in [
            (
                O::PATHNAME,
                &[
                    "/users/:id",
                    "/a/:b/c/:d",
                    "/static/*",
                    "/:a.json",
                    "/x/*.css",
                    "*/edit",
                    "/users/:id?",
                    "/files/:path*",
                    "/files/:path+",
                    "/a{/b}?",
                    "/:a{/b}?",
                    "/a/*?",
                    "{/:a.json}?",
                    "{:a-x}",
                    "/{:a}x",
                    ":a?",
                    "*?",
                ][..],
                &[
                    "/:id(\\d+)",
                    "/:a-:b",
                    "/:a.:b?",
                    "/:a{.json}?",
                    "/:a?/b",
                    "/{a}+",
                    "/*/:id",
                    "/**",
                    "*{x}?",
                    "{:a}{:b}",
                    "/{:a}*",
                    "{/a:b}*",
                    "{/:a-}+",
                    "/:a*/b",
                    "{:a}:b(.*)",
                ][..],
            ),
            (
                O::HOSTNAME,
                &["*.example.com", ":sub.example.com", "a.:b", "a{.:b}*"][..],
                &[
                    "{:a-}:b.c",
                    "*.:b",
                    "{*.}?example.:tld?",
                    "{:sub.}?example.com",
                ][..],
            ),
            (
                O::DEFAULT,
                &["q=:q", "http{s}?", ":a", "{a}?", ":a.x", "*x"][..],
                &["a=:a&b=:b", ":a{.x}?", "{:a}+", "(a)", ":a+", ":x{y}*"][..],
            ),
            (
                ignore_case(O::PATHNAME),
                &["/foo", "/users/:id", "/s/*"][..],
                &["/{a}*"][..],
            ),
        ] {
            for (list, want) in [(yes, true), (no, false)] {
                for pattern in list {
                    let got = Steps::of(&parts(pattern, &options).unwrap(), &options);
                    assert_eq!(got.is_some(), want, "{pattern} {got:?}");
                }
            }
        }
        // The 2 limits.
        let many = |n: usize| (0..n).map(|i| format!("/:a{i}")).collect::<String>();
        for (pattern, want) in [
            (many(MAX_PARTS), true),
            (many(MAX_PARTS + 1), false),
            (format!("/:a/{}", "x".repeat(MAX_TEXT - 2)), true),
            (format!("/:a/{}", "x".repeat(MAX_TEXT - 1)), false),
        ] {
            let got = Steps::of(&parts(&pattern, &O::PATHNAME).unwrap(), &O::PATHNAME);
            assert_eq!(got.is_some(), want, "{} bytes", pattern.len());
        }
    }

    /// What each kind of step takes, and each way out of a match.
    #[test]
    fn matches() {
        type Case = (
            &'static str,
            &'static str,
            Option<&'static [Option<&'static str>]>,
        );
        let cases: &[Case] = &[
            ("/users/:id", "/users/7", Some(&[Some("7")])),
            ("/users/:id", "/users/", None),
            ("/users/:id", "/users", None),
            ("/users/:id", "/users/7/", None),
            ("/users/:id", "/users/a%2fb", Some(&[Some("a%2fb")])),
            ("/a/:b/c/:d", "/a/1/c/2", Some(&[Some("1"), Some("2")])),
            ("/a/:b/c/:d", "/a//c/2", None),
            ("/a/:b/c/:d", "/a/1/x/2", None),
            ("/static/*", "/static/", Some(&[Some("")])),
            ("/static/*", "/static/a//b/", Some(&[Some("a//b/")])),
            ("/static/*", "/static", None),
            ("/x/*.css", "/x/a.css.css", Some(&[Some("a.css")])),
            ("/x/*.css", "/x/.css", Some(&[Some("")])),
            ("/x/*.css", "/x/css", None),
            ("/:a.json", "/b.json", Some(&[Some("b")])),
            ("/:a.json", "/.json", None),
            ("/:a.json", "/b/c.json", None),
            ("/:a.json", "/json", None),
            ("/users/:id?", "/users", Some(&[None])),
            ("/users/:id?", "/users/7", Some(&[Some("7")])),
            ("/users/:id?", "/users/", None),
            ("/a{/b}?", "/a", Some(&[])),
            ("/a{/b}?", "/a/b", Some(&[])),
            ("/a{/b}?", "/a/b/b", None),
            ("/a/*?", "/a", Some(&[None])),
            ("/a/*?", "/a/", Some(&[Some("")])),
            ("*?", "", Some(&[None])),
            ("*?", "x", Some(&[Some("x")])),
            ("/f/:p*", "/f", Some(&[None])),
            ("/f/:p*", "/f/a/b", Some(&[Some("a/b")])),
            ("/f/:p*", "/f/a//b", None),
            ("/f/:p*", "/f/a/", None),
            ("/f/:p+", "/f", None),
            ("/f/:p+", "/f/a", Some(&[Some("a")])),
            ("{/:a.json}?", "", Some(&[None])),
            ("{/:a.json}?", "/x.json", Some(&[Some("x")])),
        ];
        for (pattern, input, want) in cases {
            let parts = parts(pattern, &O::PATHNAME).unwrap();
            let steps = Steps::of(&parts, &O::PATHNAME).unwrap_or_else(|| panic!("{pattern}"));
            let want = want.map(|w| w.iter().map(|g| g.map(str::as_bytes)).collect::<Vec<_>>());
            assert_eq!(exec(&steps, input.as_bytes()), want, "{pattern} {input}");
            let re = Re::of(&parts, &O::PATHNAME);
            assert_eq!(
                re.exec(input.as_bytes()),
                want,
                "{pattern} {input}: the regex"
            );
        }
        // Ignore case: the texts only, and only ASCII.
        let mut options = O::PATHNAME;
        options.ignore_case = true;
        let steps = |p: &str| Steps::of(&parts(p, &options).unwrap(), &options).unwrap();
        assert_eq!(
            exec(&steps("/Ab/:c"), b"/aB/Xy"),
            Some(vec![Some(&b"Xy"[..])])
        );
        assert_eq!(
            exec(&steps("/x/*.Css"), b"/X/a.cSS"),
            Some(vec![Some(&b"a"[..])])
        );
        assert_eq!(exec(&steps("/ab"), b"/AB"), Some(vec![]));
        assert_eq!(exec(&steps("/ab"), b"/A"), None);
        assert_eq!(exec(&steps("/*.css"), b"/s"), None);
        assert_eq!(exec(&steps("/@"), b"/`"), None);
    }

    /// 300,000 random pairs of a pattern and an input: the steps give what a matcher gives that
    /// tries all ways of the regular expression in the order of an engine.
    #[test]
    fn steps_give_what_the_regular_expression_gives() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        const TEXTS: [&str; 9] = ["/", "a", ".", "b", "/a", ".a", "ab", "//", "a/"];
        const ENDS: [&str; 6] = ["", "", "", "?", "*", "+"];
        let (mut with_steps, mut with_regex, mut matched, mut undefined) = (0, 0, 0, 0);
        // Only a pattern with steps has pairs: 5.
        while with_steps < 60_000 {
            let options = [O::PATHNAME, O::PATHNAME, O::HOSTNAME, O::DEFAULT][below(4)];
            let n = 1 + below(4);
            let mut pattern = String::new();
            for i in 0..n {
                let end = if i + 1 == n {
                    ENDS[below(6)]
                } else {
                    ENDS[below(4)]
                };
                let text = |k: usize| TEXTS[k % TEXTS.len()];
                let part = match below(7) {
                    0 | 1 => text(below(9)).to_string(),
                    2 => format!("/:n{i}{end}"),
                    3 => format!("{{{}:n{i}}}{end}", text(below(9))),
                    4 => format!("{{:n{i}\\{}}}{end}", ["/", ".", "."][below(3)]),
                    5 => format!("{{{}*{}}}{end}", text(below(9)), ["", ".a"][below(2)]),
                    _ => format!("{{{}}}{end}", text(below(9))),
                };
                pattern.push_str(&part);
            }
            let Ok(parts) = parts(&pattern, &options) else {
                continue;
            };
            let Some(steps) = Steps::of(&parts, &options) else {
                with_regex += 1;
                continue;
            };
            with_steps += 1;
            let re = Re::of(&parts, &options);
            let names = generate_regular_expression_and_name_list(&parts, &options).1;
            for _ in 0..5 {
                let mut input = String::new();
                if below(2) == 0 {
                    // Close to the pattern: its texts, and other values of its groups.
                    for p in &parts {
                        if below(8) == 0 {
                            continue;
                        }
                        input.push_str(&String::from_utf8_lossy(&p.value));
                        input.push_str(&String::from_utf8_lossy(&p.prefix));
                        if p.part_type != UrlPatternPartType::FixedText {
                            for _ in 0..below(4) {
                                input.push_str(TEXTS[below(9)]);
                            }
                        }
                        input.push_str(&String::from_utf8_lossy(&p.suffix));
                    }
                } else {
                    for _ in 0..below(6) {
                        input.push_str(TEXTS[below(9)]);
                    }
                }
                let got = exec(&steps, input.as_bytes());
                assert_eq!(
                    got,
                    re.exec(input.as_bytes()),
                    "{pattern} on {input}: {steps:?}"
                );
                assert_eq!(steps.run(input.as_bytes(), |_| ()), got.is_some());
                if let Some(groups) = got {
                    assert_eq!(groups.len(), names.len(), "{pattern}");
                    matched += 1;
                    undefined += groups.iter().filter(|g| g.is_none()).count();
                }
            }
        }
        // Both kinds of pattern, and both answers, are in the pairs.
        assert!(with_regex > 20_000, "{with_regex}");
        assert!(
            matched > 60_000 && undefined > 2_000,
            "{matched} {undefined}"
        );
    }

    /// A provider that makes and asks no regex.
    struct NoRegex;

    impl RegexProvider for NoRegex {
        type Regex = ();
        type Error = String;
        fn create(&mut self, pattern: &str, _: bool) -> Result<Option<()>, String> {
            Err(pattern.to_string())
        }
        fn search(&mut self, _: &str, (): &()) -> Result<Option<Vec<Option<String>>>, String> {
            Err("search".to_string())
        }
        fn is_match(&mut self, _: &str, (): &()) -> Result<bool, String> {
            Err("is_match".to_string())
        }
    }

    /// The component type STEPS: no call of the provider, the names and the pattern string of the
    /// type REGEXP.
    #[test]
    fn the_component_has_no_regex() {
        let compile = |pattern: &str, options: &O| {
            UrlPatternComponent::compile(&mut NoRegex, pattern.as_bytes(), &mut identity, options)
        };
        let c = compile("/a/:b/c/:d?", &O::PATHNAME).unwrap();
        assert_eq!(c.component_type, UrlPatternComponentType::Steps);
        assert!(c.regexp.is_none() && !c.has_regexp_groups);
        assert_eq!(&*c.pattern, b"/a/:b/c/:d?");
        assert_eq!(c.group_name_list.concat(), b"bd");
        assert_eq!(c.fast_test(&mut NoRegex, b"/a/1/c"), Ok(true));
        assert_eq!(c.fast_test(&mut NoRegex, b"/a/1"), Ok(false));
        let groups = c.fast_match(&mut NoRegex, b"/a/1/c").unwrap().unwrap();
        let r = c.create_component_match_result(b"/a/1/c", groups);
        assert_eq!(
            r.groups,
            [(b"b".to_vec(), Some(b"1".to_vec())), (b"d".to_vec(), None)]
        );
        assert_eq!(c.fast_match(&mut NoRegex, b"/a"), Ok(None));
        // A fixed text is STEPS when case is ignored, EXACT_MATCH when not.
        let mut options = O::PATHNAME;
        options.ignore_case = true;
        let c = compile("/foo", &options).unwrap();
        assert_eq!(c.component_type, UrlPatternComponentType::Steps);
        assert_eq!(c.fast_test(&mut NoRegex, b"/FOO"), Ok(true));
        // Any other pattern asks the provider.
        assert!(compile("/:a-:b", &O::PATHNAME).is_err());
    }
}
