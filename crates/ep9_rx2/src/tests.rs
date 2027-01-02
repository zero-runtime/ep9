//! The machine code against the interpreter, on the same steps: the same outcome, the same
//! registers. And the fused form of the interpreter ([`Hot`]) against both: these tests run in a
//! release build too, where its steps are tail calls.
//!
//! ```text
//! fixture patterns of ep9_rx1 x their subjects and fixed ones x every start x both forms
//!   (a debug build checks each proven read too: a false proof is a panic)
//! 200 random patterns, long subjects (scans, skips, polls), the stack, the memory, the unwinder
//! ```

use std::cell::OnceCell;
use std::collections::BTreeMap;

use ep9_rx1::bytecode::StandardCharacterSet;
use ep9_rx1::interpreter::native::{Hot, Op, Ops, Seat, Step, interpret};
use ep9_rx1::interpreter::{BacktrackStack, Outcome, POLL_INTERVAL};
use ep9_rx1::{Flags, Limits, Regex, Scratch, Subject};

use crate::lower::lower;
use crate::seat::{HEAT, UNITS_PER_HEAT, WAITS_AGAIN};
use crate::x64::{X64, unwind_info};
use crate::{Exec, Isolate, Native};

const FIXTURES: [&str; 2] = [
    include_str!("../../ep9_rx1/tests/compiler_exec.txt"),
    include_str!("../../ep9_rx1/tests/bytecode_start.txt"),
];

/// The most polls of an exec of the interpreter in a test that compares: a random pattern may never
/// end. The machine code has other loops with ticks (it runs some turns before it looks for a
/// skip), so it may poll more.
const POLLS: u32 = 400;

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn regex(pattern: &[u16], flags: &str) -> Option<Regex> {
    let flags = Flags::parse(&units(flags)).expect("flags");
    Regex::new(pattern, flags).ok()
}

/// The escapes of the fixtures: `\\` and `\uXXXX`.
fn unescape(s: &str) -> Vec<u16> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let len = match rest.as_bytes() {
            [b'\\', b'u', ..] => {
                out.push(u16::from_str_radix(&rest[2..6], 16).expect("\\uXXXX"));
                6
            }
            [b'\\', ..] => {
                out.push(0x5c);
                2
            }
            _ => {
                out.push(c as u16);
                1
            }
        };
        rest = &rest[len..];
    }
    out
}

/// The patterns of the fixtures, each with its subjects.
fn fixtures() -> BTreeMap<(String, Vec<u16>), Vec<Vec<u16>>> {
    let mut out = BTreeMap::<_, Vec<Vec<u16>>>::new();
    for line in FIXTURES.iter().flat_map(|text| text.lines()) {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let subjects = out
            .entry((f[0].replace('-', ""), unescape(f[1])))
            .or_default();
        let subject = unescape(f[2]);
        if !subjects.contains(&subject) {
            subjects.push(subject);
        }
    }
    assert!(out.len() > 300, "{} patterns", out.len());
    out
}

/// The interpreter on the steps, or their fused form, for each exec.
#[derive(Default)]
struct Steps {
    /// One for each form of subjects.
    hot: [OnceCell<Option<Hot>>; 2],
    fused: std::cell::Cell<bool>,
}

impl Seat for Steps {
    fn exec(
        &self,
        ops: &Ops,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
        each: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome> {
        let limits = Limits::default();
        let hot = self.hot[usize::from(ops.one_byte)].get_or_init(|| Hot::of(ops));
        let mut start = start;
        loop {
            let end = if self.fused.get() {
                let hot = hot.as_ref().expect("a fused form");
                hot.run(ops, subject, start, registers, stack, limits, poll)
            } else {
                let mut stack = BacktrackStack::new();
                interpret(ops, subject, start, registers, &mut stack, limits, poll)
            };
            if end != Outcome::Match {
                return Some(end);
            }
            let Some(next) = each(registers) else {
                return Some(end);
            };
            start = next;
        }
    }
}

/// One pattern with each way to run it.
struct Both {
    regex: Regex,
    steps: Steps,
    native: Native,
    scratch: Scratch,
    name: String,
}

impl Both {
    fn new(pattern: &[u16], flags: &str) -> Both {
        Both::with(regex(pattern, flags).expect("a pattern"), pattern, flags)
    }

    fn with(regex: Regex, pattern: &[u16], flags: &str) -> Both {
        Both {
            regex,
            steps: Steps::default(),
            native: Native::default(),
            scratch: Scratch::default(),
            name: format!("/{}/{flags}", String::from_utf16_lossy(pattern)),
        }
    }

    /// The outcome, the capture registers of a match, and the polls. With an isolate the machine
    /// code runs, else the steps ([`Steps`]).
    fn exec(
        &mut self,
        isolate: Option<&Isolate>,
        subject: Subject<'_>,
        start: usize,
        max_polls: u32,
    ) -> (Outcome, Vec<i32>, u32) {
        let mut polls = 0;
        let mut poll = || {
            polls += 1;
            polls > max_polls
        };
        let mut registers = Vec::new();
        let (regex, scratch) = (&self.regex, &mut self.scratch);
        // The poll at the entry is the caller's.
        let outcome = match isolate {
            _ if poll() => Outcome::Interrupted,
            None => {
                let (steps, r) = (Some(&self.steps), &mut registers);
                regex.exec_registers_with(subject, start, r, scratch, steps, &mut poll)
            }
            Some(isolate) => {
                let seat = Exec {
                    isolate,
                    native: &self.native,
                };
                regex.exec_registers_with(
                    subject,
                    start,
                    &mut registers,
                    scratch,
                    Some(&seat),
                    &mut poll,
                )
            }
        };
        if outcome != Outcome::Match {
            registers.clear();
        }
        (outcome, registers, polls)
    }

    /// Runs both ways and compares.
    fn check(&mut self, isolate: &Isolate, subject: Subject<'_>, start: usize) -> Outcome {
        let a = self.exec(None, subject, start, POLLS);
        if a.0 == Outcome::Interrupted {
            return a.0;
        }
        let b = self.exec(Some(isolate), subject, start, 100 * POLLS);
        assert_eq!(
            (a.0, &a.1),
            (b.0, &b.1),
            "{} on {:?} from {start}: the interpreter, the machine code",
            self.name,
            short(subject)
        );
        self.steps.fused.set(true);
        let c = self.exec(None, subject, start, 100 * POLLS);
        self.steps.fused.set(false);
        assert_eq!(
            (a.0, &a.1),
            (c.0, &c.1),
            "{} on {:?} from {start}: the interpreter, the fused form",
            self.name,
            short(subject)
        );
        a.0
    }

    /// All matches from the start of `subject` (at most 20), in one run of [`ep9_rx1::Made::exec_each`]
    /// on each engine and with one exec for each match: the same registers. The run gets another
    /// buffer after each match.
    fn check_all(&mut self, isolate: &Isolate, subject: Subject<'_>) {
        let next = |m: &[i32]| {
            let to = m[1] as usize + usize::from(m[0] == m[1]);
            (to <= subject.len()).then_some(to)
        };
        let mut one = Vec::new();
        let mut at = Some(0);
        while let Some(start) = at.filter(|_| one.len() < 20) {
            let (end, registers, _) = self.exec(None, subject, start, POLLS);
            if end == Outcome::Interrupted {
                return;
            }
            at = (end == Outcome::Match).then(|| next(&registers)).flatten();
            if end == Outcome::Match {
                one.push(registers);
            }
        }
        let native = &self.native;
        for seat in [None, Some(&Exec { isolate, native })] {
            let mut each = Vec::new();
            let mut registers = Vec::new();
            let made = self.regex.made(subject).expect("the code is made");
            // (The quick check is the caller's.)
            if !made.rejects(subject, 0) {
                let (memory, poll) = (&mut self.scratch, &mut || false);
                made.exec_each(subject, 0, &mut registers, memory, seat, poll, |r| {
                    each.push(std::mem::take(r));
                    let m = each.last().expect("a match");
                    next(m).filter(|_| each.len() < 20)
                });
            }
            let seat = seat.is_some();
            assert_eq!(each, one, "{} on {}: {seat}", self.name, short(subject));
        }
    }

    /// [`Both::check`] in each form that the subject has, from each start in `starts`.
    fn check_forms(
        &mut self,
        isolate: &Isolate,
        subject: &[u16],
        starts: impl Iterator<Item = usize>,
    ) {
        let bytes: Option<Vec<u8>> = subject.iter().map(|&c| u8::try_from(c).ok()).collect();
        for start in starts {
            self.check(isolate, Subject::Utf16(subject), start);
            if let Some(bytes) = &bytes {
                self.check(isolate, Subject::Latin1(bytes), start);
            }
            if start == 0 {
                self.check_all(isolate, Subject::Utf16(subject));
                if let Some(bytes) = &bytes {
                    self.check_all(isolate, Subject::Latin1(bytes));
                }
            }
        }
    }
}

fn short(subject: Subject<'_>) -> String {
    match subject {
        Subject::Latin1(s) => format!("{} bytes {:?}", s.len(), &s[..s.len().min(40)]),
        Subject::Utf16(s) => format!("{} units {:x?}", s.len(), &s[..s.len().min(40)]),
    }
}

#[test]
fn the_fixtures_run_the_same() {
    let isolate = Isolate::new(true);
    let fixed = ["", "aAbBzZ09_ -\n\r\t.$^", "éÉſKİı😀𐀀x", "xaaaaaaaaay"].map(units);
    let mut patterns = Vec::new();
    for ((flags, pattern), mut subjects) in fixtures() {
        let mut both = Both::new(&pattern, &flags);
        subjects.extend(fixed.iter().cloned());
        subjects.push(pattern);
        for subject in &subjects {
            both.check_forms(&isolate, subject, 0..=subject.len());
        }
        patterns.push(both);
    }
    let stats = isolate.stats();
    // Each program ran as machine code, to its end.
    assert_eq!((stats.refused, stats.retries), (0, 0), "{stats:?}");
    assert!(stats.made > 400, "{stats:?}");
    // Few reads need a check that the interpreter's program has not: most are proven.
    assert!(stats.checks < stats.made as usize / 4, "{stats:?}");
    drop(patterns);
    let stats = isolate.stats();
    assert_eq!((stats.used, stats.chunks), (0, 1), "all code is freed");
}

/// A move of the position by 2 when the facts know no place around it: 6 entries of the stack are
/// known, and the position is under the 8 old values of 4 groups. The unit before the start of the
/// text is a `z` here, which the lookbehind must not see.
#[test]
fn a_move_over_unknown_places_reads_nothing_before_the_subject() {
    let isolate = Isolate::new(true);
    let mut both = Both::new(
        &units("^(?:zq|a(?:[^]\\2(p)(q)(r)(s)|[^](?<=zab)))+[^]{2}"),
        "",
    );
    let text = b"zabXXXX";
    let two = text.map(u16::from);
    for start in 0..text.len() {
        both.check(&isolate, Subject::Latin1(&text[1..]), start);
        both.check(&isolate, Subject::Utf16(&two[1..]), start);
    }
    let outcome = both.exec(Some(&isolate), Subject::Latin1(&text[1..]), 0, POLLS);
    assert_eq!(outcome.0, Outcome::NoMatch);
    assert_eq!(isolate.stats().refused, 0);
}

/// The map of the word class has 256 entries, so a loaded word of 2 units is no index for it. (Steps
/// made by hand: no pattern is known that has these two in a row. The debug build checks the index.)
#[test]
fn two_units_are_no_index_of_the_word_class() {
    let step = |op| Step { op, to: 3 };
    for units in [1, 2] {
        let mut ops = Ops::default();
        ops.one_byte = true;
        ops.steps = vec![
            step(Op::LoadUnchecked { units, cp: 0 }),
            step(Op::NotInClass(StandardCharacterSet::Word)),
            step(Op::Succeed),
            step(Op::Fail),
        ];
        let seat = Exec {
            isolate: &Isolate::new(true),
            native: &Native::default(),
        };
        let subject = Subject::Latin1(b"ab");
        let (mut registers, mut stack) = (Vec::new(), Vec::new());
        let mut stop = |_: &mut Vec<i32>| None;
        let (poll, stack) = (&mut || false, &mut stack);
        let outcome = seat.exec(&ops, subject, 0, &mut registers, stack, poll, &mut stop);
        let one = [Outcome::Match, Outcome::NoMatch][usize::from(units) - 1];
        assert_eq!(outcome, Some(one), "{units} units");
    }
}

/// xorshift64*.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n
    }

    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }

    fn pattern(&mut self, depth: usize, groups: &mut usize, out: &mut String) {
        for _ in 0..1 + self.below(3) {
            match self.below(if depth == 0 { 6 } else { 12 }) {
                0..=2 => out.push_str(self.of(&["a", "b", "ab", "c", "é", "k", "xyz", "1"])),
                3 | 4 => out.push_str(self.of(&[
                    ".", "\\w", "\\W", "\\d", "\\s", "\\S", "[ab]", "[^ab]", "[a-f0-9]", "[^\\n]",
                    "[ω-ώk]", "[^x-z]",
                ])),
                5 => {
                    let one = self.of(&[
                        "\\b", "\\B", "^", "$", "\\1", "\\2", "(?<=ab)", "(?<!..)", "(?<=a.b)",
                    ]);
                    // A back reference to a group that is not there is an escape: fine too.
                    out.push_str(one);
                    continue;
                }
                kind => {
                    out.push_str(match kind {
                        6 | 7 => {
                            *groups += 1;
                            "("
                        }
                        8 | 9 => "(?:",
                        10 => self.of(&["(?=", "(?!"]),
                        _ => self.of(&["(?<=", "(?<!"]),
                    });
                    self.pattern(depth - 1, groups, out);
                    if self.below(2) == 0 {
                        out.push('|');
                        self.pattern(depth - 1, groups, out);
                    }
                    out.push(')');
                    if kind > 9 {
                        continue;
                    }
                }
            }
            if self.below(3) == 0 {
                out.push_str(self.of(&["*", "+", "?", "*?", "+?", "??", "{2}", "{1,3}", "{2,}?"]));
            }
        }
    }
}

#[test]
fn random_patterns_run_the_same() {
    let isolate = Isolate::new(true);
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut matches = 0;
    for _ in 0..200 {
        let mut pattern = String::new();
        random.pattern(2, &mut 0, &mut pattern);
        let flags = random.of(&["", "i", "g", "y", "s", "m", "gi", "u", "iu", "im"]);
        let pattern = units(&pattern);
        // Some are no patterns with the flag u.
        let Some(regex) = regex(&pattern, flags) else {
            continue;
        };
        let mut both = Both::with(regex, &pattern, flags);
        for _ in 0..6 {
            let subject: String = (0..random.below(40))
                .map(|_| {
                    random.of(&[
                        "a", "b", "c", "A", "k", "K", "1", " ", "\n", "xyz", "é", "É", "x", "_",
                    ])
                })
                .collect();
            let mut subject = units(&subject);
            if random.below(3) == 0 {
                subject.extend(units("\u{212a}ω😀a"));
            }
            for start in [0, random.below(subject.len() + 1)] {
                let outcome = both.check(&isolate, Subject::Utf16(&subject), start);
                matches += usize::from(outcome == Outcome::Match);
                both.check_forms(&isolate, &subject, std::iter::once(start));
            }
        }
    }
    let stats = isolate.stats();
    assert_eq!((stats.refused, stats.retries), (0, 0), "{stats:?}");
    assert!(matches > 400, "{matches} matches");
}

/// Long subjects: the vector scans, the skips and their ends.
#[test]
fn long_subjects_run_the_same() {
    let isolate = Isolate::new(true);
    let patterns = [
        ("[^\\n]*;", ""),
        ("[a-z]+x", "g"),
        ("\\w+\\s", "g"),
        ("\"[^\"]*\"", "g"),
        ("(?:foo|bar|qux)1", "g"),
        ("agggtaaa|tttaccct", "ig"),
        ("[cgt]gggtaaa|tttaccc[acg]", "ig"),
        (">.*\\n|\\n", "g"),
        (".*?z", "g"),
        ("(\\w+) \\1", "g"),
        ("(?<=q)u", "g"),
        // Scans that go back.
        ("(?<=q[^q]*);", ""),
        ("(?<!^[^x]*)[;g]", ""),
        ("[^]*end$", ""),
        ("\\u{1f600}+", "gu"),
    ];
    let mut random = Random(77);
    for (pattern, flags) in patterns {
        let mut both = Both::new(&units(pattern), flags);
        for len in [15, 16, 17, 31, 33, 64, 100, 300, 5000, 70_000] {
            let mut text: Vec<u8> = (0..len)
                .map(|_| b"acgtttaccc aggg"[random.below(15)])
                .collect();
            for (i, what) in [&b"x\n"[..], b"foo1", b"\"q u\"", b"agggtaaa", b"z;end"]
                .iter()
                .enumerate()
            {
                let at = len * (i + 1) / 6;
                if at + what.len() <= len {
                    text[at..at + what.len()].copy_from_slice(what);
                }
            }
            let two: Vec<u16> = text.iter().map(|&c| u16::from(c)).collect();
            for start in [0, 1, len / 2, len - 1, len] {
                both.check(&isolate, Subject::Latin1(&text), start);
                both.check(&isolate, Subject::Utf16(&two), start);
            }
        }
    }
    let stats = isolate.stats();
    assert_eq!((stats.refused, stats.retries), (0, 0), "{stats:?}");
}

/// The steps of the fused form are tail calls in a release build: loops of some million steps run on
/// a stack that has room for less than one byte a step.
#[test]
fn the_fused_form_needs_no_native_stack() {
    /// Takes the steps of a program.
    struct Take(std::cell::RefCell<Vec<Ops>>);
    impl Seat for Take {
        fn exec(
            &self,
            ops: &Ops,
            _: Subject<'_>,
            _: usize,
            _: &mut Vec<i32>,
            _: &mut Vec<i32>,
            _: &mut dyn FnMut() -> bool,
            _: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
        ) -> Option<Outcome> {
            self.0.borrow_mut().push(ops.clone());
            Some(Outcome::NoMatch)
        }
    }
    let text = b"aabcaa1 ".repeat(100_000);
    let wide: Vec<u16> = text.iter().map(|&c| u16::from(c)).collect();
    let mut runs = Vec::new();
    for pattern in [
        // A choice, a class, a group with its registers.
        "^(?:[a-c]|\\d|\\s)*$",
        "^(?:(a)|(b)|(c)|(1)|( ))*$",
        // A back reference, looks to both sides, counted and lazy loops.
        "^(?:(a)\\1|[^a])*$",
        "^(?:(?=a)a|(?!a)[^])*$",
        "^(?:a(?<=a)|(?<!x)[^a])*$",
        "^(?:[a-c]{1,3}|[1 ]{2})*$",
        "^(?:[^]{2}?)*?$",
        // Many tries: each one fails after some steps.
        "a(?:a|b)c1",
        "(?:aa|bc|ca)x",
        "\\w+x",
    ] {
        let pattern = units(pattern);
        let regex = regex(&pattern, "").expect("a pattern");
        for subject in [Subject::Latin1(&text), Subject::Utf16(&wide)] {
            let take = Take(Vec::new().into());
            let (r, scratch) = (&mut Vec::new(), &mut Scratch::default());
            regex.exec_registers_with(subject, 0, r, scratch, Some(&take), &mut || false);
            runs.extend(take.0.into_inner());
        }
    }
    assert_eq!(runs.len(), 20);
    let small = std::thread::Builder::new().stack_size(96 << 10);
    let ends = small.spawn(move || {
        let mut ends = Vec::new();
        for ops in &runs {
            let hot = Hot::of(ops).expect("a fused form");
            let subject = if ops.one_byte {
                Subject::Latin1(&text)
            } else {
                Subject::Utf16(&wide)
            };
            let (r, stack) = (&mut Vec::new(), &mut Vec::new());
            let end = hot.run(ops, subject, 0, r, stack, Limits::default(), &mut || false);
            ends.push((end, r[1]));
        }
        ends
    });
    let ends = ends.expect("a thread").join().expect("no panic");
    for (i, end) in ends.iter().enumerate() {
        let matches = i < 14;
        let expected = if matches {
            Outcome::Match
        } else {
            Outcome::NoMatch
        };
        assert_eq!(end.0, expected, "run {i}");
        assert!(!matches || end.1 == 800_000, "run {i}: {end:?}");
    }
}

/// The poll: at the entry, and in each kind of loop.
#[test]
fn a_poll_ends_each_loop() {
    let isolate = Isolate::new(true);
    let text = vec![b'a'; 40 * 65_536];
    for (pattern, len) in [
        // Backtracks without an end.
        ("(?:a*)*b", 400),
        ("(?:a|a)*b", 400),
        // A loop with a skip, a scan, a table scan.
        ("[a-z]*;", text.len()),
        ("[^b]*?b", text.len()),
        ("[bc]", text.len()),
        ("(?:b[ac]|c[de])x", text.len()),
    ] {
        let mut both = Both::new(&units(pattern), "");
        let subject = Subject::Latin1(&text[..len]);
        // The entry, and one more.
        for max in [0, 1, 5] {
            let (outcome, _, polls) = both.exec(Some(&isolate), subject, 0, max);
            assert_eq!(
                (outcome, polls),
                (Outcome::Interrupted, max + 1),
                "{pattern}: poll {max} said true"
            );
        }
    }

    // A poll can be due when the code asks for a scan (first pattern) or a skip. These runs are
    // short: if such a poll is lost, they end with no more polls.
    let stops = b"zzz;zzz".repeat(8_000);
    for (pattern, text) in [("^(?:[^;]*;)*?x", &stops[..]), ("(?:a*)*b", &text[..16])] {
        let mut both = Both::new(&units(pattern), "");
        let (outcome, _, polls) = both.exec(Some(&isolate), Subject::Latin1(text), 0, 50);
        assert_eq!((outcome, polls), (Outcome::Interrupted, 51), "{pattern}");
    }
    assert_eq!(isolate.stats().refused, 0);

    // A run that ends has at least the polls that its backtracks ask for.
    let mut both = Both::new(&units("(?:a|b)*?c"), "y");
    let (a, b) = (
        both.exec(None, Subject::Latin1(&text[..20_000]), 0, u32::MAX),
        both.exec(
            Some(&isolate),
            Subject::Latin1(&text[..20_000]),
            0,
            u32::MAX,
        ),
    );
    assert_eq!((a.0, b.0), (Outcome::NoMatch, Outcome::NoMatch));
    assert!(b.2 >= 20_000 / POLL_INTERVAL, "{} and {} polls", a.2, b.2);
}

/// The backtrack stack grows; near the cap the interpreter takes over, so the overflow is at the
/// same place.
#[test]
fn the_stack_grows_and_ends_the_same() {
    let isolate = Isolate::new(true);
    let mut text = vec![b'a'; 300_000];
    text.push(b'c');
    let mut both = Both::new(&units("^(?:a|b)*c"), "");
    let outcome = both.check(&isolate, Subject::Latin1(&text), 0);
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(isolate.stats().retries, 0, "the machine code had room");

    let small = Isolate::with_limits(
        true,
        Limits {
            stack_entries: 5000,
        },
    );
    let mut both = Both::new(&units("^(?:a|b)*c"), "");
    let outcome = both.check(&small, Subject::Latin1(&text), 0);
    assert_eq!(outcome, Outcome::Match);
    assert_eq!(small.stats().retries, 1, "the interpreter ran it");

    // The real cap, 16,777,216 entries.
    let text = vec![b'a'; 9_000_000];
    let mut both = Both::new(&units("^(?:a|b)*c"), "");
    let outcome = both.exec(Some(&isolate), Subject::Latin1(&text), 0, u32::MAX);
    assert_eq!(outcome.0, Outcome::StackOverflow);
    assert_eq!(isolate.stats().retries, 1);
}

/// A program gets its code after some execs, at once on a long subject, and never twice.
#[test]
fn a_program_gets_code_when_it_is_hot() {
    let isolate = Isolate::new(false);
    let mut both = Both::new(&units("a[bc]+d"), "");
    let subject = Subject::Latin1(b"xxabcbd");
    for _ in 1..HEAT {
        both.check(&isolate, subject, 0);
    }
    assert!(!both.native.has_code(true));
    both.check(&isolate, subject, 0);
    assert!(both.native.has_code(true) && !both.native.has_code(false));
    let long = HEAT as usize * UNITS_PER_HEAT;
    both.check(&isolate, Subject::Utf16(&vec![97; long]), 0);
    assert!(both.native.has_code(false));
    both.check(&isolate, subject, 0);
    assert_eq!(isolate.stats().made, 2);

    // With one start, or a start near the end, an exec reads a few units of a long text.
    // (The text starts as a match does, else the quick check ends the exec.)
    let long = [&b"bbbbbb"[..], &vec![b'a'; long]].concat();
    for (pattern, flags) in [("b+c", "y"), ("^b+c", ""), ("b[cd]$", "")] {
        let mut both = Both::new(&units(pattern), flags);
        for _ in 1..HEAT {
            both.check(&isolate, Subject::Latin1(&long), 0);
        }
        assert!(!both.native.has_code(true), "{pattern}");
        both.check(&isolate, Subject::Latin1(&long), 0);
        assert!(both.native.has_code(true), "{pattern}");
    }
}

/// A pattern with much code: a load and two compares for each of the 1,000 units.
fn big(i: usize) -> Both {
    Both::new(&units(&format!("k{i}{}", "[b-f]".repeat(1000))), "")
}

/// With no room for its code a program asks for a GC, at first and after many execs, and the
/// interpreter runs it. When enough other programs are dead it gets its code.
#[test]
fn a_program_with_no_room_waits_and_asks_for_a_gc() {
    let isolate = Isolate::new(true);
    let subject = Subject::Latin1(b"k0bcdefk1");
    let run = |both: &mut Both| both.exec(Some(&isolate), subject, 0, POLLS).0;
    let mut live = Vec::new();
    // Interrupted: the last one found no room, and the owner of the isolate has to look.
    while live.last_mut().is_none_or(|b| run(b) == Outcome::NoMatch) {
        assert!(!isolate.take_gc_request() && live.len() < 1000);
        live.push(big(live.len()));
    }
    let mut waits = live.pop().expect("the last one");
    let full = isolate.stats();
    assert!(isolate.is_full() && !waits.native.has_code(true));
    assert_eq!((full.made as usize, full.refused), (live.len(), 1));
    // Until it has looked, each exec with no room says so.
    assert_eq!(run(&mut waits), Outcome::Interrupted);
    assert!(
        isolate.take_gc_request() && !isolate.take_gc_request(),
        "yes, once"
    );
    // Nothing is dead: the interpreter runs it, and nobody makes the code again in vain.
    for _ in 3..WAITS_AGAIN {
        assert_eq!(run(&mut waits), Outcome::NoMatch);
    }
    assert_eq!(isolate.stats(), full);
    assert_eq!(run(&mut waits), Outcome::Interrupted, "time to ask again");
    // Programs die, up to a quarter of the memory.
    while isolate.is_full() {
        live.pop().expect("live programs hold the memory");
    }
    assert!(isolate.take_gc_request());
    assert_eq!(run(&mut waits), Outcome::NoMatch);
    assert!(waits.native.has_code(true) && live.len() > 10);
}

/// Making code does not recurse: an exec near the end of the native stack may do it (the VM checks
/// the stack only before the compile of the pattern, which does recurse).
#[test]
fn making_code_needs_little_stack() {
    let pattern = units("(?:(a+|b?)(?=[cd]*)|\\w{2,5}(x|y|(z(?:1|2)+))*)*\\1end");
    // The bytecode of the form.
    let mut both = Both::new(&pattern, "i");
    both.exec(None, Subject::Latin1(b"end"), 0, POLLS);
    let regex = both.regex;
    let run = move || {
        let isolate = Isolate::new(true);
        let mut both = Both::with(regex, &pattern, "i");
        both.check(&isolate, Subject::Latin1(b"aabbx1z12end"), 0);
        assert_eq!(isolate.stats().made, 1);
    };
    // The VM keeps at least 128 KiB below its limit.
    let thread = std::thread::Builder::new().stack_size(96 << 10);
    let thread = thread.spawn(run).expect("a thread");
    thread.join().expect("the exec");
}

/// The steps of a pattern for one text form, as a seat sees them.
pub(crate) fn with_ops(regex: &Regex, one_byte: bool, f: &mut dyn FnMut(&Ops)) {
    struct Look<'a>(std::cell::RefCell<&'a mut dyn FnMut(&Ops)>);
    impl Seat for Look<'_> {
        fn exec(
            &self,
            ops: &Ops,
            _: Subject<'_>,
            _: usize,
            _: &mut Vec<i32>,
            _: &mut Vec<i32>,
            _: &mut dyn FnMut() -> bool,
            _: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
        ) -> Option<Outcome> {
            (self.0.borrow_mut())(ops);
            Some(Outcome::NoMatch)
        }
    }
    let look = Look(std::cell::RefCell::new(f));
    // Empty: the quick check says nothing about it.
    let subject = match one_byte {
        true => Subject::Latin1(&[]),
        false => Subject::Utf16(&[]),
    };
    regex.exec_registers_with(
        subject,
        0,
        &mut Vec::new(),
        &mut Scratch::default(),
        Some(&look),
        &mut || false,
    );
}

/// The Windows form of the x86-64 text, on every host: the entry and the exit are the bytes that
/// its unwind data tells, and all code between them is that of the System V form.
#[test]
fn the_windows_text_has_the_same_body() {
    // push rbp, rbx, rsi, rdi; sub rsp, 40; mov rbx, rcx.
    const ENTRY: [u8; 11] = [
        0x55, 0x53, 0x56, 0x57, 0x48, 0x83, 0xec, 40, 0x48, 0x89, 0xcb,
    ];
    // add rsp, 40; pop rdi, rsi, rbx, rbp; ret.
    const EXIT: [u8; 9] = [0x48, 0x83, 0xc4, 40, 0x5f, 0x5e, 0x5b, 0x5d, 0xc3];
    // push rbp; mov rbp, rsp; push rbx; sub rsp, 8; mov rbx, rdi.
    const UNIX_ENTRY: [u8; 12] = [
        0x55, 0x48, 0x89, 0xe5, 0x53, 0x48, 0x83, 0xec, 8, 0x48, 0x89, 0xfb,
    ];
    // Version 1; a prologue of 8 bytes; 5 codes: alloc 40, push rdi, rsi, rbx, rbp.
    assert_eq!(
        unwind_info(false)[..14],
        [0x01, 8, 5, 0, 8, 0x42, 4, 0x70, 3, 0x60, 2, 0x30, 1, 0x50]
    );
    // Leaf Windows form: Version 1; 1-byte prologue (`push rsi`); 1 code: push rsi.
    assert_eq!(unwind_info(true)[..6], [0x01, 1, 1, 0, 1, 0x60]);
    let (mut full_texts, mut leaf_texts) = (0, 0);
    for (flags, pattern) in fixtures().into_keys() {
        let regex = regex(&pattern, &flags).expect("a pattern");
        let mut compare = |ops: &Ops| {
            let [one, two] = [true, false].map(|windows| {
                let text = lower(X64::for_system(ops.one_byte, windows), ops);
                text.expect("a text").0
            });
            assert_eq!(one.leaf, two.leaf);
            let (a, b) = (&one.desc.text, &two.desc.text);
            assert_eq!(a.len() - one.code, b.len() - two.code, "the tables");
            if one.leaf {
                // Win64 leaf starts with `push rsi` (0x56) and ends with `pop rsi; ret`.
                assert_eq!(a[0], 0x56);
                assert_eq!(a[one.epilogue..one.code], [0x5e, 0xc3]);
                // SysV leaf ends with `ret`.
                assert_eq!(b[two.epilogue..two.code], [0xc3]);
                leaf_texts += 1;
            } else {
                assert_eq!(a[..ENTRY.len()], ENTRY);
                assert_eq!(b[..UNIX_ENTRY.len()], UNIX_ENTRY);
                assert_eq!(a[one.epilogue..one.code], EXIT);
                assert_eq!(
                    b[two.epilogue..two.code][..],
                    [0x48, 0x83, 0xc4, 8, 0x5b, 0x5d, 0xc3]
                );
                // The text is one byte shorter before the body and the rel32 fields to the epilogue and
                // the tables differ, so compare the lengths of the parts.
                let (a, b) = (one.epilogue - ENTRY.len(), two.epilogue - UNIX_ENTRY.len());
                // The host call moves rcx and edx in place of rdi and esi: the same length.
                assert_eq!(a, b, "the body");
                full_texts += 1;
            }
        };
        with_ops(&regex, true, &mut compare);
        with_ops(&regex, false, &mut compare);
    }
    assert!(
        full_texts + leaf_texts > 400,
        "{full_texts} + {leaf_texts} texts"
    );
    assert!(
        full_texts > 100 && leaf_texts > 20,
        "{full_texts} full, {leaf_texts} leaf"
    );
}

/// The system unwinder walks through the machine code: a poll sees its caller's caller.
#[test]
fn the_unwinder_walks_through_the_code() {
    #[inline(never)]
    fn the_caller_of_the_exec(both: &mut Both, isolate: &Isolate) -> Vec<String> {
        let mut traces = Vec::new();
        let seat = Exec {
            isolate,
            native: &both.native,
        };
        let text = [b'a'; 400];
        let outcome = both.regex.exec_registers_with(
            Subject::Latin1(&text),
            0,
            &mut Vec::new(),
            &mut both.scratch,
            Some(&seat),
            &mut || {
                traces.push(std::backtrace::Backtrace::force_capture().to_string());
                traces.len() == 3
            },
        );
        assert_eq!(outcome, Outcome::Interrupted);
        traces
    }
    let isolate = Isolate::new(true);
    let mut both = Both::new(&units("(?:a*)*b"), "");
    let traces = the_caller_of_the_exec(&mut both, &isolate);
    // The first poll is at the entry, before the code. The others come from it.
    for (i, trace) in traces.iter().enumerate() {
        assert!(
            trace.contains("the_caller_of_the_exec"),
            "poll {i}:\n{trace}"
        );
    }
    assert_eq!(traces.len(), 3);
}

/// Exercises `ClassLoop`, `Switch`, inline exact `NotBackRef` (unset, empty, 1, 2, 16, 32, 33+),
/// inline SIMD scans across the 65536-unit poll boundary, and hostile backtracking patterns with
/// poll/time guards on both Latin-1 and UTF-16 subjects.
#[test]
fn class_loop_switch_backref_simd_and_hostile_patterns() {
    let isolate = Isolate::new(true);

    // 1. Multi-branch Switch + ClassLoop (js-tokens / tokenizer style, Latin-1 and UTF-16).
    let tok_pat = r#"\s+|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\])*"|[a-zA-Z_$][\w$]*|\d+|==|!=|<=|>=|[{}()[\];,.:+\-*\/=<>!&|?]"#;
    let mut tok = Both::new(&units(tok_pat), "y");
    let src_l1 = b"function f(a, b) { /* c */ const s = \"hi\\n\"; return a == b ? a + 1 : 0; }";
    let mut pos = 0usize;
    while pos < src_l1.len() {
        assert_eq!(
            tok.check(&isolate, Subject::Latin1(src_l1), pos),
            Outcome::Match
        );
        let (end, regs, _) = tok.exec(Some(&isolate), Subject::Latin1(src_l1), pos, POLLS);
        assert_eq!(end, Outcome::Match);
        pos = regs[1] as usize;
    }
    let src_u16 = units("const α = \"hi\\n世界\"; /* c */ return α != 0;");
    pos = 0;
    while pos < src_u16.len() {
        let end = tok.check(&isolate, Subject::Utf16(&src_u16), pos);
        if end == Outcome::Match {
            let (_, regs, _) = tok.exec(Some(&isolate), Subject::Utf16(&src_u16), pos, POLLS);
            pos = regs[1] as usize;
        } else {
            pos += 1;
        }
    }

    // 2. Inline exact forward NotBackRef across unset, empty, 1, 2, 16, 32, 33, 64 units.
    let backref_pats = [
        (r#"(['"])(?:(?!\1)[^\\\n\r]|\\(?:\r\n|[^]))*(\1)?"#, "y"),
        (r"([a-z]*):\1", ""),
        (r"(?:(x)|y)\1", ""),
    ];
    for (pat, fl) in backref_pats {
        let mut both = Both::new(&units(pat), fl);
        let mut samples: Vec<String> = vec![
            "".into(),
            "y".into(),
            "xx".into(),
            "xy".into(),
            ":".into(),
            "a:a".into(),
            "a:b".into(),
            "ab:ab".into(),
            "ab:ac".into(),
            "'hello world'".into(),
            "\"escape \\\" inside\"".into(),
            "'unterminated".into(),
        ];
        for n in [1, 2, 7, 15, 16, 31, 32, 33, 48, 64] {
            let s = "a".repeat(n);
            samples.push(format!("{s}:{s}"));
            let mut bad = s.clone();
            bad.pop();
            bad.push('b');
            samples.push(format!("{s}:{bad}"));
        }
        for s in &samples {
            let u = units(s);
            both.check(&isolate, Subject::Latin1(s.as_bytes()), 0);
            both.check(&isolate, Subject::Utf16(&u), 0);
        }
    }

    // 3. Inline SIMD scan crossing 65536-unit poll boundary (Latin-1 and UTF-16).
    for (pat, fl) in [
        (r"NEEDLE_\d+", ""),
        (r"needle_\d+", "i"),
        (r"ΩMEGA_\d+", "u"),
    ] {
        let mut both = Both::new(&units(pat), fl);
        if pat.is_ascii() {
            let mut long = vec![b'.'; 70_000];
            long.extend_from_slice(b"NEEDLE_42");
            assert_eq!(
                both.check(&isolate, Subject::Latin1(&long), 0),
                Outcome::Match
            );
            let (end, regs, _) = both.exec(Some(&isolate), Subject::Latin1(&long), 0, POLLS);
            assert_eq!((end, regs[0], regs[1]), (Outcome::Match, 70_000, 70_009));
        }
        let mut long_u16 = vec![0x03b1u16; 70_000];
        let tail = if pat.contains('Ω') {
            "ΩMEGA_42"
        } else {
            "NEEDLE_42"
        };
        long_u16.extend(units(tail));
        assert_eq!(
            both.check(&isolate, Subject::Utf16(&long_u16), 0),
            Outcome::Match
        );
        let (end, regs, _) = both.exec(Some(&isolate), Subject::Utf16(&long_u16), 0, POLLS);
        assert_eq!(end, Outcome::Match);
        assert_eq!(regs[0], 70_000);
    }

    // 4. Hostile backtracking patterns: must interrupt cleanly within a tight poll budget and
    // never hang, OOB, or crash on either Latin-1 or UTF-16.
    for pat in [r"(a+)+b", r"(a|aa)+b", r"([a-z]+)*$", r"^(a|a?)+b"] {
        let mut both = Both::new(&units(pat), "");
        let seat = Exec {
            isolate: &isolate,
            native: &both.native,
        };
        let mut bad_l1 = [b'a'; 65];
        bad_l1[64] = b'!';
        let mut bad_u16 = [u16::from(b'a'); 65];
        bad_u16[64] = u16::from(b'!');
        for subject in [Subject::Latin1(&bad_l1), Subject::Utf16(&bad_u16)] {
            let mut polls = 0u32;
            let mut regs = Vec::new();
            let outcome = both.regex.exec_registers_with(
                subject,
                0,
                &mut regs,
                &mut both.scratch,
                Some(&seat),
                &mut || {
                    polls += 1;
                    polls >= 4
                },
            );
            assert_eq!(outcome, Outcome::Interrupted, "hostile pattern {pat}");
            assert!(polls <= 4, "hostile pattern {pat} polled {polls} times");
        }
    }
}

/// Regression tests covering `/i`/`/iu`/`/iv` and lookbehind `NotBackRef`, unclosed self-backref,
/// surrogate-pair backref, exact tail/boundary SIMD scans (including `Masked3` after an early
/// false positive), static register-clear ranges on optional/zero-trip/lookaround captures, and
/// UTF-16 `>= 256` `ClassLoop` & `Switch` transitions.
#[test]
fn second_reader_backref_simd_class_loop_and_register_clear() {
    let isolate = Isolate::new(true);

    // 1. `/i`, `/iu`, `/iv`, lookbehind `NotBackRef`, unclosed self-backref, surrogate pairs,
    //    and capture length > remaining input.
    let backref_cases: &[(&str, &str, &[&str])] = &[
        (r"([a-z]+):\1", "i", &["AbC:aBc", "AbC:ab", "a:A", "ab:a"]),
        (
            r"(k)\1",
            "iu",
            &["kK", "k\u{212A}", "\u{212A}K", "k\u{212A}x", "kx"],
        ),
        (r"(s)\1", "iv", &["sS", "s\u{017F}", "\u{017F}s", "sx"]),
        (r"(?<=(\w)\1)x", "", &["aax", "abx", "ax", "x", "11x"]),
        (r"(?<=(\w+)\1)x", "i", &["abABx", "Ababx", "abcABx", "aAx"]),
        (
            r"(?<=([a-z]{35})\1)x",
            "",
            &[
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaax",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaabaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaax",
            ],
        ),
        (r"(a\1)b", "", &["ab", "aab", "b"]),
        (r"(\u{1F600})\1", "u", &["😀😀", "😀😁", "😀"]),
        (r"([a-z]+)\1", "", &["abcdefabc", "a", "aa", "aaaa"]),
    ];
    for &(pat, fl, subjects) in backref_cases {
        let mut both = Both::new(&units(pat), fl);
        for &s in subjects {
            let u = units(s);
            both.check_forms(&isolate, &u, 0..=u.len());
        }
    }

    // 2. Exact SIMD tail lengths (0..=66) and Masked3 with early false positive + 70k gap.
    for (pat, fl, needle) in [
        (r"Z\d", "", "Z9"),
        (r"z\d", "i", "Z9"),
        (r"(?:foo|bar)9", "", "bar9"),
        (r"agggtaaa|tttaccct|agggtaac", "i", "tttaccct"),
    ] {
        let mut both = Both::new(&units(pat), fl);
        for len in [0usize, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65] {
            let base = "x".repeat(len);
            let with_hit = format!("{base}{needle}");
            for s in [&base, &with_hit] {
                let u = units(s);
                both.check(&isolate, Subject::Latin1(s.as_bytes()), 0);
                both.check(&isolate, Subject::Utf16(&u), 0);
            }
        }
    }
    // Masked3 false positive near start followed by > 65536 non-matching bytes and a final match.
    {
        let mut both = Both::new(&units("agggtaaa|tttaccct|cgggtaaa"), "");
        let mut hay = b"xxagggxxxx".to_vec();
        hay.resize(70_000, b'z');
        hay.extend_from_slice(b"tttaccct");
        assert_eq!(
            both.check(&isolate, Subject::Latin1(&hay), 0),
            Outcome::Match
        );
        let (end, regs, _) = both.exec(Some(&isolate), Subject::Latin1(&hay), 0, POLLS);
        assert_eq!((end, regs[0], regs[1]), (Outcome::Match, 70_000, 70_008));
    }

    // 3. Static register-clear range (`clear_from..clear_to`) across optional groups, zero-trip
    //    quantifiers, alternations, lookahead/lookbehind, and multi-match `exec_each`.
    for (pat, fl, sub) in [
        (r"(a)?b", "g", "ab b ab b"),
        (r"(a)*b", "g", "aab b ab"),
        (r"(a)|(b)", "g", "abba"),
        (r"(?=(a))?b", "g", "b ab b"),
        (r"(?<=(a)?)b", "g", "ab xb ab"),
        (r"^(a)?b$", "", "b"),
        (r"^(a)|(b)$", "", "b"),
    ] {
        let mut both = Both::new(&units(pat), fl);
        let u = units(sub);
        both.check_forms(&isolate, &u, 0..=u.len());
    }

    // 4. UTF-16 `>= 256` in `ClassLoop` and `Switch` (negated classes, `.+` with/without `/s`,
    //    line separators `U+2028`/`U+2029`, and wide characters).
    for (pat, fl, sub) in [
        (r"[^a-z]+", "g", "αβγ\u{2028}123abcΩ\u{FFFF}"),
        (r".+", "g", "αβ\u{2028}γ\u{2029}δ\nε"),
        (r".+", "gs", "αβ\u{2028}γ\u{2029}δ\nε"),
        (r"\w+|\s+|[^\w\s]+", "gy", "abc αβ 123\u{2028}Ω"),
    ] {
        let mut both = Both::new(&units(pat), fl);
        let u = units(sub);
        both.check_forms(&isolate, &u, 0..=u.len());
    }

    let stats = isolate.stats();
    assert_eq!((stats.refused, stats.retries), (0, 0), "{stats:?}");
}
