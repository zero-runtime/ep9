//! Random patterns: the machine code against the interpreter, with a page of no access right before
//! and right after the text. A read outside the text ends the test process.
//!
//! ```text
//! | no access | text ............ | no access |     the text at the left end, then at the right end
//! ```
//!
//! For each pattern: both text forms, some subjects, each start; the outcome and all registers of
//! a match. The backtrack stack starts small, so it grows; one with a low cap has entries past its
//! cap that must stay as they are. Some runs are stopped at a random poll, and code that was made
//! before runs again after other code came and went.
//!
//! | Kind | Patterns |
//! |---|---|
//! | 1 | all that the syntax has, in all flags |
//! | 2 | far places, many registers, large counts: the long forms of the instructions |
//! | 3 | small ones over two letters, with many lookbehinds, back references and captures |
//!
//! Longer runs by hand: `RX2_KIND`, `RX2_SEED`, `RX2_FROM` (the first pattern), `RX2_COUNT` and
//! `RX2_THREADS`. A pattern depends on its seed, its number and its kind only. With `RX2_OUT` (a
//! folder) each thread writes the pattern that it runs to a file first, so a crash has a name.

use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ep9_platform::va::{Reservation, allocation_granularity, page_size};
use ep9_rx1::interpreter::native::{Ops, Seat, interpret};
use ep9_rx1::interpreter::{BacktrackStack, Outcome};
use ep9_rx1::{Flags, Limits, Regex, Scratch, Subject};

use crate::tests::with_ops;
use crate::{Exec, Isolate, Native};

// ---- the pages ----------------------------------------------------------------------------

/// Memory for a text, with a part of no access on each side.
struct Pages {
    all: Reservation,
    /// The first byte of the text memory in `all`, and its length.
    at: usize,
    len: usize,
}

impl Pages {
    fn new() -> Pages {
        let part = page_size().max(64 << 10);
        let size = (3 * part).next_multiple_of(allocation_granularity());
        let all = Reservation::reserve(size).expect("address space");
        // Only this part can be read: the rest of a reservation has no access.
        all.commit(part, part).expect("memory");
        Pages {
            all,
            at: part,
            len: part,
        }
    }

    /// A copy of `text` at the left or at the right end. What is next to it on the other side looks
    /// like more text (`rest`).
    fn put<T: Copy>(&mut self, text: &[T], rest: &[T], right: bool) -> &[T] {
        let room = self.len / size_of::<T>();
        let first = std::ptr::with_exposed_provenance_mut::<T>(self.all.base() + self.at);
        // SAFETY: committed memory of this value, page aligned, `u8` or `u16`, all of it written (a
        // new page is 0); `&mut self` until the text is out of use.
        let all = unsafe { std::slice::from_raw_parts_mut(first, room) };
        let at = if right { room - text.len() } else { 0 };
        for i in 0..64.min(room - text.len()) {
            let next = if right { at - 1 - i } else { text.len() + i };
            all[next] = rest[i % rest.len()];
        }
        let text_here = &mut all[at..at + text.len()];
        text_here.copy_from_slice(text);
        text_here
    }
}

// ---- the patterns -------------------------------------------------------------------------

/// splitmix64: a stream for each pattern number, so a run can start at any of them.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 33) as usize % n
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn of<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

const LITERALS: &[&str] = &[
    "a", "b", "c", "ab", "ba", "abc", "aab", "z", "k", "K", "s", "S", "1", "_", " ", "\\n", "\\r",
    "é", "É", "ÿ", "ß", "µ", "foo", "bar", "abcd", "aaaa", "xyzxyz", "\\x00", "\\xff",
];
const WIDE: &[&str] = &[
    "\\u017f",
    "\\u212a",
    "\\u03c9",
    "\\u2126",
    "\\ud83d\\ude00",
    "\\ud83d",
    "\\ude00",
    "\\u4e2d",
    "\\u2028",
    "\\uffff",
    "\\u0178",
    "\\u1e9e",
];
const CLASSES: &[&str] = &[
    ".",
    "\\w",
    "\\W",
    "\\d",
    "\\D",
    "\\s",
    "\\S",
    "[ab]",
    "[^ab]",
    "[a-f0-9]",
    "[^\\n]",
    "[^]",
    "[]",
    "[abc]",
    "[^a]",
    "[a-z]",
    "[A-Za-z_]",
    "[é-ü]",
    "[^é]",
    "[\\s\\S]",
    "[a-cx-z]",
    "[\\w-]",
    "[^\\w]",
    "[\\x80-\\xff]",
    "[k]",
    "[ks]",
    "[aeiou0-9_]",
];
const WIDE_CLASSES: &[&str] = &[
    "[\\u03c9-\\u03cek]",
    "[^x-\\u017f]",
    "[\\u2028a]",
    "[\\ud83d]",
    "[\\ud83d\\ude00]",
    "[^\\ud83d\\ude00]",
    "[\\ude00-\\ude4fa]",
    "[\\u0100-\\uffff]",
    "[\\u017f\\u212a]",
];
const U_CLASSES: &[&str] = &[
    "\\p{L}",
    "\\P{L}",
    "\\p{Lu}",
    "[^\\p{Ll}]",
    "[\\u{1f600}-\\u{1f64f}]",
    "[^\\u{1f600}]",
    "\\u{1f600}",
    "[a\\u{1f600}]",
    "\\p{Emoji}",
    "\\p{Script=Greek}",
];
const V_CLASSES: &[&str] = &[
    "[\\w--[a-c]]",
    "[[a-z]&&[aeiou]]",
    "[\\q{ab|c|foo}]",
    "[^\\p{L}]",
    "[\\p{L}--[a-z]]",
    "[\\q{ab|abc|}]",
    "[\\q{\\u{1f600}|ab|z}]",
];
const QUANTIFIERS: &[&str] = &[
    "*", "+", "?", "*?", "+?", "??", "{2}", "{0}", "{1,3}", "{2,}?", "{0,2}?", "{3,5}", "{2,}",
    "{0,1}", "{1}", "{4}", "{1,2}?", "{7,9}",
];

struct Pattern {
    source: String,
    flags: String,
}

struct Maker<'r> {
    r: &'r mut Random,
    out: String,
    groups: usize,
    names: usize,
    unicode: char,
    wide: bool,
    /// The few pieces that this pattern is made of: so texts match often.
    pieces: Vec<&'static str>,
    /// Loops around this place.
    loops: usize,
}

impl Maker<'_> {
    fn alternatives(&mut self, depth: usize) {
        let n = match self.r.below(12) {
            0..=6 => 1,
            7..=9 => 2,
            10 => 3,
            _ => 4,
        };
        for i in 0..n {
            if i > 0 {
                self.out.push('|');
            }
            // An empty one now and then.
            if n > 1 && self.r.one_in(8) {
                continue;
            }
            for _ in 0..1 + self.r.below(3) {
                self.term(depth);
            }
        }
    }

    fn words(&mut self) {
        let n = 3 + self.r.below(10);
        for i in 0..n {
            if i > 0 {
                self.out.push('|');
            }
            for _ in 0..1 + self.r.below(4) {
                let piece = self.r.of(&self.pieces);
                self.out.push_str(piece);
            }
        }
    }

    fn quantifier(&mut self) {
        if self.r.one_in(3) {
            let q = self.r.of(QUANTIFIERS);
            self.out.push_str(q);
        }
    }

    fn term(&mut self, depth: usize) {
        match self.r.below(if depth == 0 { 13 } else { 25 }) {
            0..=4 => {
                let piece = self.r.of(&self.pieces);
                self.out.push_str(piece);
                self.quantifier();
            }
            5..=8 => {
                let class = match self.r.below(8) {
                    0 | 1 if self.unicode == 'v' => self.r.of(V_CLASSES),
                    0..=2 if self.unicode != '-' => self.r.of(U_CLASSES),
                    3 if self.wide => self.r.of(WIDE_CLASSES),
                    _ => self.r.of(CLASSES),
                };
                self.out.push_str(class);
                self.quantifier();
            }
            9 | 10 => {
                let anchor = self.r.of(&["^", "$", "\\b", "\\B", "^", "$"]);
                self.out.push_str(anchor);
            }
            // A back reference: its number comes at the end, when all groups are known.
            11 | 12 => {
                self.out.push(self.r.of(&['\u{1}', '\u{1}', '\u{2}']));
                self.quantifier();
            }
            13..=16 => {
                self.groups += 1;
                if self.r.one_in(4) {
                    self.names += 1;
                    let n = self.names;
                    let _ = write!(self.out, "(?<n{n}>");
                } else {
                    self.out.push('(');
                }
                self.inside(depth);
                self.quantifier_of_group();
            }
            17 | 18 => {
                self.out.push_str("(?:");
                self.inside(depth);
                self.quantifier_of_group();
            }
            19 | 20 => {
                let open = self.r.of(&["(?=", "(?!"]);
                self.out.push_str(open);
                self.inside(depth);
                // Annex B: a lookahead with a quantifier.
                if self.unicode == '-' && self.r.one_in(5) {
                    self.quantifier();
                }
            }
            21..=23 => {
                let open = self.r.of(&["(?<=", "(?<!", "(?<="]);
                self.out.push_str(open);
                self.inside(depth);
            }
            _ => {
                let open = self
                    .r
                    .of(&["(?i:", "(?-i:", "(?s:", "(?m:", "(?-s:", "(?i-m:"]);
                self.out.push_str(open);
                self.inside(depth);
                self.quantifier_of_group();
            }
        }
    }

    fn inside(&mut self, depth: usize) {
        if self.r.one_in(12) {
            self.words();
        } else {
            self.alternatives(depth - 1);
        }
        self.out.push(')');
    }

    fn quantifier_of_group(&mut self) {
        if self.r.one_in(2) && self.loops < 4 {
            self.loops += 1;
            let q = self.r.of(QUANTIFIERS);
            self.out.push_str(q);
        }
    }
}

/// Kind 1.
fn pattern(r: &mut Random) -> Pattern {
    let mut flags = String::new();
    for (c, n) in [('d', 8), ('g', 4), ('i', 3), ('m', 4), ('s', 4)] {
        if r.one_in(n) {
            flags.push(c);
        }
    }
    let unicode = r.of(&['-', '-', '-', '-', 'u', 'u', 'v']);
    if unicode != '-' {
        flags.push(unicode);
    }
    if r.one_in(5) {
        flags.push('y');
    }
    let wide = r.one_in(3);
    let mut pieces: Vec<&'static str> = (0..2 + r.below(3)).map(|_| r.of(LITERALS)).collect();
    if wide {
        pieces.push(r.of(WIDE));
        pieces.push(r.of(WIDE));
    }
    let depth = r.of(&[1, 2, 2, 3, 3, 4]);
    let mut m = Maker {
        r,
        out: String::new(),
        groups: 0,
        names: 0,
        unicode,
        wide,
        pieces,
        loops: 0,
    };
    if m.r.one_in(10) {
        m.words();
    } else {
        m.alternatives(depth);
    }
    let (out, groups, names) = (m.out, m.groups, m.names);
    let mut source = String::new();
    for c in out.chars() {
        match c {
            '\u{2}' if names > 0 => {
                let _ = write!(source, "\\k<n{}>", 1 + r.below(names));
            }
            '\u{1}' | '\u{2}' if groups > 0 => {
                // In a group of its own, so a digit after it is not a part of it.
                let _ = write!(source, "(?:\\{})", 1 + r.below(groups));
            }
            '\u{1}' | '\u{2}' => source.push('b'),
            c => source.push(c),
        }
    }
    Pattern { source, flags }
}

const TEXTS: &[&str] = &[
    "a", "b", "c", "ab", "ba", "abc", "aab", "z", "k", "K", "s", "S", "1", "_", " ", "\n", "\r",
    "é", "É", "ÿ", "ß", "µ", "foo", "bar", "abcd", "aaaa", "xyzxyz", "\0", "ÿ", "A", "B",
];
const WIDE_TEXTS: &[&str] = &[
    "ſ", "K", "ω", "Ω", "😀", "中", "\u{2028}", "\u{ffff}", "Ÿ", "ẞ",
];

fn subject(r: &mut Random, source: &str, wide: bool) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    // Pieces that the pattern has come more often.
    let known: Vec<&str> = TEXTS
        .iter()
        .chain(if wide { WIDE_TEXTS } else { &[] })
        .copied()
        .filter(|t| source.contains(t) || r.one_in(12))
        .collect();
    let n = match r.below(20) {
        0 => 0,
        1..=8 => r.below(5),
        9..=17 => r.below(14),
        18 => 20 + r.below(60),
        _ => 60 + r.below(300),
    };
    for _ in 0..n {
        if known.is_empty() || r.one_in(10) {
            let list = if wide && r.one_in(2) {
                WIDE_TEXTS
            } else {
                TEXTS
            };
            let t = r.of(list);
            out.extend(t.encode_utf16());
        } else {
            out.extend(r.of(&known).encode_utf16());
        }
        if wide && r.one_in(10) {
            out.push(r.of(&[0xd83d, 0xde00, 0xde01, 0xd800]));
        }
    }
    out
}

// ---- both ways ----------------------------------------------------------------------------

#[derive(Default, Debug)]
struct Counts {
    patterns: usize,
    not_patterns: usize,
    execs: usize,
    matches: usize,
    /// Execs that the polls stopped, in the interpreter.
    endless: usize,
    /// Execs of machine code that a random poll stopped.
    stopped: usize,
    /// Execs that the machine code gave back to the interpreter: a check of its own failed.
    given_back: usize,
    /// Forms of a pattern that got no code.
    refused: usize,
    /// Execs of code that was made some patterns before.
    again: usize,
}

const MARK: i32 = 0x5a5a_1234;
const POLLS: u32 = 24;

/// An exec to run again later, with its code.
struct Kept {
    name: String,
    regex: Rc<Regex>,
    native: Native,
    text: Vec<u16>,
    one_byte: bool,
    start: usize,
    outcome: Outcome,
    registers: Vec<i32>,
}

struct Bench {
    pages: Pages,
    isolate: Isolate,
    /// With a cap of `cap` entries for the stack.
    small: Isolate,
    cap: usize,
    interpreter: BacktrackStack,
    kept: Vec<Kept>,
    counts: Counts,
}

/// What an exec gives, and how it was asked: the text, the start.
type Done = (Vec<u16>, usize, Outcome, Vec<i32>);

impl Bench {
    fn new() -> Bench {
        let cap = 100;
        Bench {
            pages: Pages::new(),
            isolate: Isolate::new(true),
            small: Isolate::with_limits(true, Limits { stack_entries: cap }),
            cap,
            interpreter: BacktrackStack::default(),
            kept: Vec::new(),
            counts: Counts::default(),
        }
    }

    /// One exec of the machine code on a guarded copy of the text.
    #[allow(clippy::too_many_arguments)]
    fn native(
        &mut self,
        ops: &Ops,
        native: &Native,
        small: bool,
        text: &[u16],
        one_byte: bool,
        start: usize,
        right: bool,
        first: usize,
        polls: u32,
    ) -> (Option<Outcome>, Vec<i32>) {
        let mut n = 0;
        let mut poll = || {
            n += 1;
            n > polls
        };
        let mut registers = Vec::new();
        let isolate = if small { &self.small } else { &self.isolate };
        let seat = Exec { isolate, native };
        // A stack with a part that the run may not touch.
        let mut stack = if small {
            vec![MARK; self.cap + 64]
        } else {
            vec![0; first]
        };
        let outcome = if one_byte {
            let bytes: Vec<u8> = text.iter().map(|&c| c as u8).collect();
            let text = self.pages.put(&bytes, b"abba", right);
            seat.exec(
                ops,
                Subject::Latin1(text),
                start,
                &mut registers,
                &mut stack,
                &mut poll,
                &mut |_: &mut Vec<i32>| None,
            )
        } else {
            let text = self
                .pages
                .put(text, &[97, 98, 98, 97, 0xde00, 0xd83d], right);
            seat.exec(
                ops,
                Subject::Utf16(text),
                start,
                &mut registers,
                &mut stack,
                &mut poll,
                &mut |_: &mut Vec<i32>| None,
            )
        };
        if small && stack.len() >= self.cap + 64 {
            let past = &stack[self.cap..];
            assert!(past.iter().all(|&e| e == MARK), "a push past the stack");
        }
        (outcome, registers)
    }

    /// Runs `p` on the texts, in both forms.
    fn run(&mut self, r: &mut Random, p: &Pattern, texts: &[Vec<u16>]) {
        let name = format!("/{}/{}", p.source, p.flags);
        let units: Vec<u16> = p.source.encode_utf16().collect();
        let flags = Flags::parse(&p.flags.encode_utf16().collect::<Vec<_>>()).expect("flags");
        let Ok(regex) = Regex::new(&units, flags) else {
            self.counts.not_patterns += 1;
            return;
        };
        let regex = Rc::new(regex);
        self.counts.patterns += 1;
        for one_byte in [true, false] {
            let texts: Vec<&Vec<u16>> = texts
                .iter()
                .filter(|t| !one_byte || t.iter().all(|&c| c < 256))
                .collect();
            // The first text is the sample of the compiler.
            if let Some(first) = texts.first() {
                let bytes: Vec<u8> = first.iter().map(|&c| c as u8).collect();
                let s = if one_byte {
                    Subject::Latin1(&bytes)
                } else {
                    Subject::Utf16(first)
                };
                let mut scratch = Scratch::default();
                regex.exec_registers(s, 0, &mut Vec::new(), &mut scratch, &mut || true);
            }
            let native = Native::default();
            let mut keep = None;
            let small_native = Native::default();
            let refused = self.isolate.stats().refused;
            with_ops(&regex, one_byte, &mut |ops| {
                for text in &texts {
                    let done = self.text(r, ops, &native, &small_native, text, one_byte, &name);
                    keep = done.or(keep.take());
                }
            });
            self.counts.refused += (self.isolate.stats().refused - refused) as usize;
            if let Some((text, start, outcome, registers)) = keep
                && native.has_code(one_byte)
                && r.one_in(4)
            {
                self.kept.push(Kept {
                    name: name.clone(),
                    regex: Rc::clone(&regex),
                    native,
                    text,
                    one_byte,
                    start,
                    outcome,
                    registers,
                });
            }
        }
        self.old(r);
    }

    /// Code that was made before runs as before, after other code came and went.
    fn old(&mut self, r: &mut Random) {
        if self.kept.is_empty() {
            return;
        }
        let i = r.below(self.kept.len());
        let k = self.kept.swap_remove(i);
        with_ops(&k.regex, k.one_byte, &mut |ops| {
            let (o, regs) = self.native(
                ops,
                &k.native,
                false,
                &k.text,
                k.one_byte,
                k.start,
                true,
                64,
                8 * POLLS,
            );
            assert_eq!(o, Some(k.outcome), "{} later", k.name);
            if k.outcome == Outcome::Match {
                assert_eq!(regs, k.registers, "{} later", k.name);
            }
            self.counts.again += 1;
        });
        if self.kept.len() < 60 || r.one_in(3) {
            self.kept.push(k);
        }
        if self.kept.len() > 100 {
            self.kept.clear();
        }
    }

    /// One text: some starts of it, or all.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        r: &mut Random,
        ops: &Ops,
        native: &Native,
        small_native: &Native,
        text: &[u16],
        one_byte: bool,
        name: &str,
    ) -> Option<Done> {
        let mut keep = None;
        let bytes: Vec<u8> = text.iter().map(|&c| c as u8).collect();
        let s = if one_byte {
            Subject::Latin1(&bytes)
        } else {
            Subject::Utf16(text)
        };
        let mut starts: Vec<usize> = (0..=text.len()).collect();
        if starts.len() > 40 {
            let n = if text.len() > 1000 { 3 } else { 12 };
            starts = (0..n).map(|_| r.below(text.len() + 1)).collect();
            starts.extend([0, 1, text.len() - 1, text.len()]);
        }
        let mut endless = 0;
        for start in starts {
            let mut registers = Vec::new();
            let mut stack = std::mem::take(&mut self.interpreter);
            let mut polls = 0;
            let outcome = interpret(
                ops,
                s,
                start,
                &mut registers,
                &mut stack,
                Limits::default(),
                &mut || {
                    polls += 1;
                    polls > POLLS
                },
            );
            self.interpreter = stack;
            self.counts.execs += 1;
            let what = || {
                format!(
                    "{} on {} units {:x?} one byte {one_byte} from {start}",
                    &name[..name.floor_char_boundary(600)],
                    text.len(),
                    &text[..text.len().min(400)]
                )
            };
            if outcome == Outcome::Interrupted {
                self.counts.endless += 1;
                endless += 1;
                // Its reads are of interest all the same.
                for right in [false, true] {
                    self.native(
                        ops, native, false, text, one_byte, start, right, 1024, POLLS,
                    );
                }
                if endless > 3 {
                    break;
                }
                continue;
            }
            self.counts.matches += usize::from(outcome == Outcome::Match);
            for right in [false, true] {
                let first = 33 + r.below(80);
                let (o, regs) = self.native(
                    ops,
                    native,
                    false,
                    text,
                    one_byte,
                    start,
                    right,
                    first,
                    40 * POLLS,
                );
                // No code: too much of it ([`Counts::refused`]).
                if let Some(o) = o {
                    assert_eq!(o, outcome, "{}", what());
                    if o == Outcome::Match {
                        assert_eq!(regs, registers, "{}", what());
                    }
                }
            }
            if r.one_in(3) {
                let right = r.one_in(2);
                let (o, regs) = self.native(
                    ops,
                    small_native,
                    true,
                    text,
                    one_byte,
                    start,
                    right,
                    0,
                    40 * POLLS,
                );
                if let Some(o) = o {
                    assert_eq!(o, outcome, "small stack: {}", what());
                    if o == Outcome::Match {
                        assert_eq!(regs, registers, "small stack: {}", what());
                    }
                }
            }
            if r.one_in(8) {
                // A stop at a random poll: stopped, or the same.
                let polls = r.below(3) as u32;
                let right = r.one_in(2);
                let (o, _) = self.native(
                    ops, native, false, text, one_byte, start, right, 1024, polls,
                );
                assert!(
                    o == Some(Outcome::Interrupted) || o == Some(outcome) || o.is_none(),
                    "stopped at {polls}: {}",
                    what()
                );
                self.counts.stopped += usize::from(o == Some(Outcome::Interrupted));
            }
            if keep.is_none() || r.one_in(9) {
                keep = Some((text.to_vec(), start, outcome, registers));
            }
        }
        keep
    }
}

fn number(name: &str) -> Option<usize> {
    std::env::var(name).ok().and_then(|v| v.parse().ok())
}

/// Runs the patterns `0..count` of a kind on 4 threads, each with an isolate of its own.
fn run(kind: usize, seed: usize, count: usize) {
    let seed = number("RX2_SEED").unwrap_or(seed);
    let from = number("RX2_FROM").unwrap_or(0);
    let count = number("RX2_COUNT").unwrap_or(count);
    let folder = std::env::var("RX2_OUT").ok();
    let next = AtomicUsize::new(from);
    let thread = |t: usize| {
        let mut bench = Bench::new();
        loop {
            let i = next.fetch_add(1, Relaxed);
            if i >= from + count {
                break;
            }
            let mut r = Random((seed as u64) << 40 ^ (i as u64) << 8);
            let (p, texts) = match kind {
                1 => {
                    let p = pattern(&mut r);
                    let texts = (0..5).map(|i| subject(&mut r, &p.source, i > 2));
                    let texts = texts.collect();
                    (p, texts)
                }
                2 => far(&mut r),
                _ => tight(&mut r),
            };
            if let Some(folder) = &folder {
                let now = format!("{i}\t/{}/{}\n", p.source, p.flags);
                std::fs::write(format!("{folder}/now-{kind}-{t}.txt"), now).expect("a file");
            }
            bench.run(&mut r, &p, &texts);
        }
        bench.kept.clear();
        let stats = bench.isolate.stats();
        assert_eq!(stats.used, 0, "all code is freed");
        bench.counts.given_back = stats.retries as usize;
        bench.counts
    };
    let threads = number("RX2_THREADS").unwrap_or(4);
    let all: Vec<Counts> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..threads).map(|t| s.spawn(move || thread(t))).collect();
        let joined = threads.into_iter().map(|t| t.join().expect("a thread"));
        joined.collect()
    });
    let sum = |f: fn(&Counts) -> usize| all.iter().map(f).sum::<usize>();
    println!("{all:#?}");
    assert_eq!(sum(|c| c.patterns + c.not_patterns), count);
    // The code ran each exec to its end. A few patterns with counts in counts need too much code.
    assert_eq!(sum(|c| c.given_back), 0);
    assert!(sum(|c| c.refused) <= if kind == 2 { count / 10 } else { count / 1000 });
    assert!(sum(|c| c.patterns) > count / 2 && sum(|c| c.matches) > count);
    assert!(sum(|c| c.stopped) > 0 && sum(|c| c.again) > count / 4);
}

#[test]
fn patterns_of_all_kinds_read_only_the_text() {
    run(1, 5, 2000);
}

#[test]
fn far_places_read_only_the_text() {
    run(2, 5, 200);
}

/// The number is not for show: a wrong proof of a read after a `PushRegister` shows at pattern 4,453,
/// one of a scan at 13,658, and a stale place after a host call (arm64) at 15,748.
#[test]
fn small_patterns_read_only_the_text() {
    run(3, 5, 20_000);
}

/// Kind 3. Small patterns over two letters: most of their steps fit the text, so a run goes deep. Many
/// lookbehinds, back references and loops with captures: what moves the position with no load.
fn tight(r: &mut Random) -> (Pattern, Vec<Vec<u16>>) {
    fn list(r: &mut Random, depth: usize, groups: &mut usize, loops: usize, out: &mut String) {
        for _ in 0..1 + r.below(4) {
            let kind = r.below(if depth == 0 { 11 } else { 20 });
            let quantifier = match kind {
                0..=4 => {
                    out.push_str(r.of(&["a", "b", ".", "[^]", "ab", "aa", "a", "b", "[^]", "ba"]));
                    r.one_in(4)
                }
                5 | 6 => {
                    out.push_str(r.of(&[
                        "[^]{2}", "[^]{3}", "[ab]", "[^a]", "\\w", "(?:ab|b)", "[^]{4}", "(?:a|bb)",
                    ]));
                    r.one_in(6)
                }
                7 | 8 => {
                    out.push('\u{1}');
                    r.one_in(8)
                }
                9 => {
                    out.push_str(r.of(&["^", "$", "\\b", "\\B", "(?!^)", "(?!$)"]));
                    false
                }
                10 => {
                    // Captures of letters that a text has not, or seldom: more stack, more undo.
                    for _ in 0..1 + r.below(5) {
                        *groups += 1;
                        out.push_str(
                            r.of(&["(p)", "(q)?", "(a)?", "(b)?", "(p)?", "(a|b)", "(a)"]),
                        );
                    }
                    false
                }
                kind => {
                    let look = match kind {
                        11..=14 => {
                            *groups += 1;
                            out.push('(');
                            false
                        }
                        15 | 16 => {
                            out.push_str("(?:");
                            false
                        }
                        17 => {
                            out.push_str(r.of(&["(?=", "(?!"]));
                            true
                        }
                        _ => {
                            out.push_str(r.of(&["(?<=", "(?<=", "(?<!"]));
                            true
                        }
                    };
                    list(r, depth - 1, groups, loops + 1, out);
                    while r.one_in(2) {
                        out.push('|');
                        list(r, depth - 1, groups, loops + 1, out);
                    }
                    out.push(')');
                    !look && loops < 3 && r.one_in(2)
                }
            };
            if quantifier {
                out.push_str(r.of(&[
                    "*", "+", "?", "{2}", "{0,2}", "*?", "+?", "{2,3}", "??", "{3}",
                ]));
            }
        }
    }
    let (mut out, mut groups) = (String::new(), 0);
    let depth = r.of(&[1, 2, 2, 3]);
    if r.one_in(3) {
        out.push('^');
    }
    list(r, depth, &mut groups, 0, &mut out);
    let mut source = String::new();
    for c in out.chars() {
        match c {
            '\u{1}' if groups > 0 => {
                let _ = write!(source, "(?:\\{})", 1 + r.below(groups));
            }
            '\u{1}' => source.push('a'),
            c => source.push(c),
        }
    }
    let flags = String::from(r.of(&["", "", "s", "y", "i", "u", "m", "sy"]));
    let texts = (0..5)
        .map(|_| {
            let n = r.of(&[0, 1, 2, 3, 3, 4, 4, 5, 6, 7, 9, 12]);
            (0..n)
                .map(|_| r.of(&[97u16, 98, 97, 98, 97, 98, 97, 98, 112, 10]))
                .collect()
        })
        .collect();
    (Pattern { source, flags }, texts)
}

/// Kind 2.
fn far(r: &mut Random) -> (Pattern, Vec<Vec<u16>>) {
    use std::iter::repeat_n;
    let near = |r: &mut Random, k: usize| (k + r.below(5)).saturating_sub(2).max(1);
    let k = r.of(&[
        14, 127, 255, 256, 511, 1024, 2047, 4094, 4096, 5000, 8191, 16383,
    ]);
    let k = near(r, k);
    let any = r.of(&[".", "[^]", "[^q]", "\\w", "[a-y]", "(?:a|b|x|y)"]);
    let word: String = (0..1 + r.below(40))
        .map(|_| r.of(&["a", "b", "x", "y"]))
        .collect();
    let n = r.of(&[9, 30, 60, 150, 300]);
    let n = near(r, n);
    let source = match r.below(14) {
        0 => format!("{any}{{{k}}}x"),
        1 => format!("x{any}{{{k}}}y"),
        2 => format!("(?<=x{any}{{{k}}})y"),
        3 => format!("(?<!^{any}{{{k}}})[xy]"),
        4 => format!("({any}{{{k}}})\\1"),
        5 => format!("(?:{any}{{{k}}}|b)+y"),
        6 => format!("^(?:(a)|(b)|{word}){{{k}}}(?:x\\1|y\\2)"),
        7 => format!("(?={any}{{{k}}}(x|y))a*?(?<=(?:^|\\1)[^]{{1,9}})"),
        8 => {
            // Many groups in a row: one flush of all of them.
            let n = r.of(&[20, 40, 200, 2100]);
            let mut s = String::new();
            for i in 0..n {
                s.push_str(r.of(&["(a)", "(b)", "([ab])", "([ab])", "(.)"]));
                if i % 60 == 59 && n < 300 {
                    s.push_str(r.of(&["?", "*", "+", "(?:x|(y))?"]));
                }
            }
            let _ = write!(s, "(?:\\{}|x)*?(?:\\{n}|(y))", 1 + r.below(n));
            if r.one_in(3) { format!("(?:{s})+") } else { s }
        }
        9 => {
            // Many groups: registers far from the first one.
            let mut s = String::from("(?:");
            for i in 0..n {
                s.push_str(r.of(&["(a)|", "(b)|", "(x(y)?)|", "(ab)|", "(?:(b)(a))|"]));
                if i % 97 == 96 {
                    s.push_str("(?=(y))\\1|");
                }
            }
            let _ = write!(s, "y)*(?:\\{}|\\{n})(x)$", 1 + r.below(n));
            s
        }
        10 => format!("(?:({word})|{any}{{{k}}}?)*?(?<=\\1x)$"),
        11 => format!("{word}{any}{{{k},}}{word}"),
        12 => format!("(?:{word}|{any}{{{}}}(?=x)|x{{{k}}}){{2}}", k / 2),
        _ => format!(
            "{}[xy]",
            repeat_n(word.as_str(), 1 + k / word.len() / 4).collect::<String>()
        ),
    };
    let flags = String::from(r.of(&["", "i", "s", "y", "u", "g", "is", "m"]));
    let length = |r: &mut Random| {
        let n = r.of(&[k, k + 1, 2 * k, 2 * k + 2, k / 2, 3 * k, n]);
        (n + r.below(4)).min(32_000)
    };
    let texts = (0..5)
        .map(|i| {
            let len = length(r);
            let mut t: Vec<u16> = match r.below(4) {
                0 => vec![97; len],
                1 => word.encode_utf16().cycle().take(len).collect(),
                _ => (0..len).map(|_| r.of(&[97u16, 97, 98, 120, 121])).collect(),
            };
            for at in [
                k,
                2 * k,
                len.saturating_sub(1),
                len.saturating_sub(k + 1),
                0,
            ] {
                if at < len && r.one_in(2) {
                    t[at] = r.of(&[120, 121]);
                }
            }
            if i > 2 && len > 0 {
                let at = r.below(len);
                t[at] = r.of(&[0x4e2d, 0xd83d, 0x2028]);
            }
            t
        })
        .collect();
    (Pattern { source, flags }, texts)
}
