// Copyright 2012 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp.cc (RegExpImpl::Compile: the sample subject and
// the order of the steps; IrregexpExec, IrregexpExecRaw) and src/objects/js-regexp.cc
// (RegExpData::QuickCheckRejects) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The backend-shaped API of RX1 (port step 5): a [`Regex`] per (source, flags), run on a
//! Latin-1 or UTF-16 [`Subject`].
//!
//! ```text
//! Regex::new   parse -> O(1) conservative register bound; eager two-byte node compile
//!                only if the bound can reach MAX_REGISTER (TooLarge shows here);
//!                the Regex keeps the source, not the tree: that is in the arena of the
//!                thread (memory.rs), as all that a compile makes
//! exec         start > length                 -> NoMatch
//!              plain text (atom.rs)           -> a text search, no code
//!              first exec of this form        -> parse again (as V8), compile (this form) and
//!                assemble:
//!                the subject is the frequency sample (128 units from the middle),
//!                position_from_end from the tree, peephole on, debug verify; kept per form
//!                (an error too: TooLarge at every exec, as V8)
//!              one-byte form, quick check     -> NoMatch when the filters reject the start
//!              the interpreter                -> Match (spans copied) / NoMatch /
//!                                                Interrupted / StackOverflow
//! ```
//!
//! The caller owns the start rules of the edge (`lastIndex`, the start inside a surrogate
//! pair): `exec` runs the code from `start` as given.

use std::cell::{Cell, OnceCell};

use ep9_mem::Arena;

use crate::atom::{self, Atom};
#[cfg(test)]
use crate::bytecode::Code;
use crate::compiler::{
    AssembleOptions, CompileOptions, FrequencyCollator, QuickCheckFilters, compile,
};
use crate::error::Error;
use crate::flags::Flags;
use crate::interpreter::decode::{Ops, decode};
use crate::interpreter::fused::{EXECS_PER_POLL, Hot, UNITS_PER_EXEC, hot_after, pays};
use crate::interpreter::native::{NoSeat, Seat};
use crate::interpreter::{self, BacktrackStack, KEEP_BYTES, Limits, Outcome};
use crate::memory::with_arena;
use crate::parser::Pattern;

/// A subject in one of the VM's two string forms. Indices are code units.
#[derive(Clone, Copy, Debug)]
pub enum Subject<'a> {
    /// One byte per unit (Latin-1): runs the one-byte code.
    Latin1(&'a [u8]),
    /// UTF-16 units, lone surrogates allowed: runs the two-byte code.
    Utf16(&'a [u16]),
}

impl Subject<'_> {
    /// The length in code units.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Subject::Latin1(s) => s.len(),
            Subject::Utf16(s) => s.len(),
        }
    }

    /// True for the empty string.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    const fn form(&self) -> usize {
        match self {
            Subject::Latin1(_) => ONE_BYTE,
            Subject::Utf16(_) => TWO_BYTE,
        }
    }
}

/// The memory an exec reuses: the registers and the backtrack stack. Rust memory only, no
/// state of a finished exec.
#[derive(Debug, Default)]
pub struct Scratch {
    registers: Vec<i32>,
    stack: BacktrackStack,
    /// The backtrack stack of machine code ([`Seat`]) and of the fused form.
    native: Vec<i32>,
    /// [`Scratch::fuse_at_once`].
    at_once: bool,
}

impl Scratch {
    /// The bytes of the backtrack stack buffer (at most
    /// [`interpreter::KEEP_BYTES`] after an exec).
    #[must_use]
    pub fn stack_bytes(&self) -> usize {
        self.stack.buffer_bytes()
    }

    /// From now on each program gets its fused form at its first exec, not after some of them: so a run
    /// over many tests, where most patterns run once, tests that form.
    pub fn fuse_at_once(&mut self) {
        self.at_once = true;
    }

    /// The same for the other stack.
    #[cfg(test)]
    pub(crate) fn native_bytes(&self) -> usize {
        self.native.capacity() * size_of::<i32>()
    }
}

/// The code of one subject form and its quick check filters.
#[derive(Debug)]
struct Built {
    /// The bytecode, which the tests look at.
    #[cfg(test)]
    code: Code<'static>,
    /// The decoded form of the bytecode: what runs.
    ops: Ops,
    /// The one-byte filters (V8 `ComputeQuickCheckFilters`; empty for two-byte code).
    filters: QuickCheckFilters,
    /// The execs so far, up to [`hot_after`]. A search counts for more ([`Built::ran`]).
    heat: Cell<u32>,
    /// What runs in place of `ops` when the program is hot; `None` inside: it stays with `ops`.
    hot: OnceCell<Option<Box<Hot>>>,
}

impl Built {
    /// One exec with no machine code, by a program that has the fused form or can still get it. Not a
    /// part of [`Made::exec_each`]: a caller with machine code has no use for it, and would save more
    /// registers. `P` is the type of the caller's poll: the compiler makes a copy of the interpreter for
    /// it, which has more registers for the loop.
    #[inline(never)]
    fn run<P: FnMut() -> bool>(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        poll: &mut P,
    ) -> Outcome {
        let hot = match self.hot.get() {
            Some(hot) => hot.as_deref(),
            None => self.warm_up(scratch.at_once),
        };
        let Some(hot) = hot else {
            let mut polls = 0;
            let poll = &mut || {
                polls += 1;
                poll()
            };
            let end = self.interpret(subject, start, registers, &mut scratch.stack, poll);
            self.ran(end, start, subject.len(), registers, polls);
            return end;
        };
        let (ops, limits, stack) = (&self.ops, Limits::default(), &mut scratch.native);
        let end = hot.run(ops, subject, start, registers, stack, limits, poll);
        if stack.capacity() * size_of::<i32>() > KEEP_BYTES {
            *stack = Vec::new();
        }
        end
    }

    /// One exec of the steps as they are.
    #[inline(always)]
    fn interpret<P: FnMut() -> bool>(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut BacktrackStack,
        poll: &mut P,
    ) -> Outcome {
        let (ops, limits) = (&self.ops, Limits::default());
        let end = match subject {
            Subject::Latin1(units) => {
                interpreter::run_ops(ops, units, start, registers, stack, limits, poll)
            }
            Subject::Utf16(units) => {
                interpreter::run_ops(ops, units, start, registers, stack, limits, poll)
            }
        };
        stack.trim();
        end
    }

    /// An exec of the steps from `start` on ended with `end`. A search that went over many units counts
    /// for more than one exec: those up to the end of its match, or all. So does one with many steps back,
    /// which are what `polls` counts.
    #[inline]
    fn ran(&self, end: Outcome, start: usize, length: usize, registers: &[i32], polls: u32) {
        let to = match (self.ops.searches, end, registers) {
            (true, Outcome::Match, &[_, to, ..]) => usize::try_from(to).unwrap_or(0),
            (true, Outcome::NoMatch, _) => length,
            _ => 0,
        };
        // A subject is shorter than 2^31 units, and an exec of a hot program is not counted.
        let more = (to.saturating_sub(start) / UNITS_PER_EXEC) as u32;
        let more = more.saturating_add(polls.saturating_mul(EXECS_PER_POLL));
        self.heat
            .set(self.heat.get().saturating_add(1).saturating_add(more));
    }

    /// The fused form, if the program is hot by now or `always`.
    #[inline(always)]
    fn warm_up(&self, always: bool) -> Option<&Hot> {
        if always || self.heat.get() >= hot_after(self.ops.steps.len()) {
            self.make_hot(always)
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn make_hot(&self, always: bool) -> Option<&Hot> {
        let made = (always || pays(&self.ops)).then(|| Hot::of(&self.ops));
        self.hot
            .get_or_init(|| made.flatten().map(Box::new))
            .as_deref()
    }
}

const ONE_BYTE: usize = 0;
const TWO_BYTE: usize = 1;

/// The source of a pattern, in one block.
#[derive(Debug)]
enum Source {
    /// Each unit is at most U+00FF.
    Latin1(Box<[u8]>),
    Utf16(Box<[u16]>),
}

impl Source {
    fn of(units: &[u16]) -> Source {
        match atom::latin1(units) {
            Some(units) => Source::Latin1(units),
            None => Source::Utf16(units.into()),
        }
    }

    fn len(&self) -> usize {
        match self {
            Source::Latin1(units) => units.len(),
            Source::Utf16(units) => units.len(),
        }
    }

    fn parse<'a>(&self, flags: Flags, arena: &'a Arena) -> Result<Pattern<'a>, Error> {
        match self {
            Source::Latin1(units) => crate::parse_latin1(units, flags, arena),
            Source::Utf16(units) => crate::parse(units, flags, arena),
        }
        .map_err(|e| e.error)
    }
}

/// A compiled pattern (V8 `IrRegExpData`): the source, and the code of each subject form,
/// made at the first exec of that form. No tree and no node graph is kept: most subjects are
/// Latin-1, so both would mostly be dead memory.
#[derive(Debug)]
pub struct Regex {
    source: Source,
    flags: Flags,
    capture_count: u32,
    /// Each named group as (name, index), sorted by name, then by index.
    named_captures: Vec<(Vec<u16>, u32)>,
    /// The text of a pattern of plain text: it runs with no code.
    atom: Option<Atom>,
    /// `[one-byte, two-byte]`.
    code: [OnceCell<Result<Built, Error>>; 2],
}

impl Regex {
    /// Parses `source` (UTF-16 units) with `flags` and runs an eager two-byte node compile
    /// only when the conservative register upper bound can reach [`crate::compiler::MAX_REGISTER`],
    /// so a pattern with too many registers still fails here, as with RX0, while normal patterns
    /// avoid a throwaway compile. Each subject form compiles and assembles at its first exec.
    ///
    /// # Errors
    ///
    /// The parse error, or [`Error::TooLarge`]. The VM's message is
    /// `Invalid regular expression: /<source>/<flags>: ` and [`Error::text`].
    pub fn new(source: &[u16], flags: Flags) -> Result<Regex, Error> {
        let source = Source::of(source);
        with_arena(|arena| {
            let pattern = source.parse(flags, arena)?;
            if crate::compiler::may_exceed_max_registers(&pattern, source.len(), arena) {
                let options = CompileOptions::for_source(false, source.len());
                compile(&pattern, flags, options, arena)?;
            }
            let named = pattern.named_captures.iter();
            Ok((
                Atom::of(&pattern, flags),
                pattern.capture_count,
                named.map(|&(name, i)| (name.to_vec(), i)).collect(),
            ))
        })
        .map(|(atom, capture_count, named_captures)| Regex {
            source,
            flags,
            capture_count,
            named_captures,
            atom,
            code: [OnceCell::new(), OnceCell::new()],
        })
    }

    /// Whether the program for this form of subjects has its fused form.
    #[cfg(test)]
    pub(crate) fn is_hot(&self, one_byte: bool) -> bool {
        let built = self.code[usize::from(!one_byte)].get();
        built.is_some_and(|b| {
            b.as_ref()
                .is_ok_and(|b| matches!(b.hot.get(), Some(Some(_))))
        })
    }

    /// The number of capturing groups (capture 0 not counted).
    #[must_use]
    pub fn capture_count(&self) -> usize {
        self.capture_count as usize
    }

    /// Each named group as (name, index), sorted by name, then by index.
    #[must_use]
    pub fn named_captures(&self) -> &[(Vec<u16>, u32)] {
        &self.named_captures
    }

    /// The flags.
    #[must_use]
    pub const fn flags(&self) -> Flags {
        self.flags
    }

    /// True when an exec of this form does not make code first: the code is made, or the
    /// pattern is plain text and needs none. Making code recurses; an exec of made code and a
    /// text search do not.
    #[inline]
    #[must_use]
    pub fn has_code(&self, one_byte: bool) -> bool {
        self.atom.is_some()
            || self.code[if one_byte { ONE_BYTE } else { TWO_BYTE }]
                .get()
                .is_some()
    }

    /// The code of one form, if made and valid.
    #[cfg(test)]
    pub(crate) fn code(&self, one_byte: bool) -> Option<&Code<'static>> {
        match self.code[if one_byte { ONE_BYTE } else { TWO_BYTE }].get() {
            Some(Ok(built)) => Some(&built.code),
            _ => None,
        }
    }

    /// Runs the pattern on `subject` from code unit `start` (V8 `IrregexpExec`). On
    /// [`Outcome::Match`], `out` holds one span per group (`out[0]` the whole match, `None`
    /// for a group that took no part); on any other outcome `out` is empty. `poll` is called
    /// at least once; a `true` ends the exec with [`Outcome::Interrupted`]. `scratch` is
    /// reused memory.
    ///
    /// # Panics
    ///
    /// If the subject has `i32::MAX` units or more (the VM's longest string is far shorter).
    pub fn exec(
        &self,
        subject: Subject<'_>,
        start: usize,
        out: &mut Vec<Option<(usize, usize)>>,
        scratch: &mut Scratch,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        self.exec_with(subject, start, out, scratch, poll, true)
    }

    /// [`Regex::exec`], with the ways around the interpreter (the text search, the quick check
    /// filters) on or off: the tests compare the two.
    pub(crate) fn exec_with(
        &self,
        subject: Subject<'_>,
        start: usize,
        out: &mut Vec<Option<(usize, usize)>>,
        scratch: &mut Scratch,
        poll: &mut dyn FnMut() -> bool,
        shortcuts: bool,
    ) -> Outcome {
        out.clear();
        if poll() {
            return Outcome::Interrupted;
        }
        let mut registers = std::mem::take(&mut scratch.registers);
        let outcome = self.run(subject, start, &mut registers, scratch, poll, shortcuts);
        if outcome == Outcome::Match {
            out.extend(
                registers
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[s, e]| (s >= 0 && e >= 0).then_some((s as usize, e as usize))),
            );
        }
        scratch.registers = registers;
        outcome
    }

    /// [`Regex::exec`] with the spans left in the registers of the interpreter: on
    /// [`Outcome::Match`], `registers` holds 2 words per group, the start and the end (a
    /// negative word: the group took no part), and nothing after them. On any other outcome
    /// `registers` is unspecified. `poll` is not called at the entry: the caller polled.
    ///
    /// # Panics
    ///
    /// As [`Regex::exec`].
    #[inline]
    pub fn exec_registers(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        self.exec_registers_with(subject, start, registers, scratch, None::<&NoSeat>, poll)
    }

    /// [`Regex::exec_registers`], with `seat` asked first, if there is one: it runs the exec or not.
    /// (Not asked for a text search, and not when the quick check ends the exec.)
    ///
    /// # Panics
    ///
    /// As [`Regex::exec`].
    #[inline(always)]
    pub fn exec_registers_with<S: Seat>(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        seat: Option<&S>,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        // Most execs find their code made, and many of them end at the quick check.
        if start <= subject.len()
            && subject.len() < i32::MAX as usize
            && let Some(made) = self.made(subject).or_else(|| self.make(subject))
        {
            if made.rejects(subject, start) {
                return Outcome::NoMatch;
            }
            return made.exec(subject, start, registers, scratch, seat, &mut || poll());
        }
        self.run(subject, start, registers, scratch, poll, true)
    }

    /// [`Regex::made`] after the code is made; `None` if it is too large.
    #[cold]
    #[inline(never)]
    fn make(&self, subject: Subject<'_>) -> Option<Made<'_>> {
        let code = &self.code[subject.form()];
        let _ = code.get_or_init(|| self.build(subject));
        self.made(subject)
    }

    /// What runs on a subject of this form with nothing to make first: so it does not recurse. `None`:
    /// the first exec of the form must make the code ([`Regex::exec_registers`]).
    #[inline(always)]
    #[must_use]
    pub fn made(&self, subject: Subject<'_>) -> Option<Made<'_>> {
        match (self.code[subject.form()].get(), &self.atom) {
            (_, Some(atom)) => Some(Made(Kind::Text(atom))),
            (Some(Ok(built)), None) => Some(Made(Kind::Code(self, built))),
            _ => None,
        }
    }

    /// The exec in general, with no poll at the entry: a start past the end, code that is too large,
    /// and the tests' exec with no shortcuts.
    #[inline(never)]
    fn run(
        &self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        poll: &mut dyn FnMut() -> bool,
        shortcuts: bool,
    ) -> Outcome {
        assert!(
            subject.len() < i32::MAX as usize,
            "a subject shorter than i32::MAX units"
        );
        if start > subject.len() {
            return Outcome::NoMatch;
        }
        let made = if let Some(atom) = &self.atom
            && shortcuts
        {
            Made(Kind::Text(atom))
        } else {
            match self.code[subject.form()].get_or_init(|| self.build(subject)) {
                Ok(built) => Made(Kind::Code(self, built)),
                Err(_) => return Outcome::TooLarge,
            }
        };
        if shortcuts && made.rejects(subject, start) {
            return Outcome::NoMatch;
        }
        made.exec(
            subject,
            start,
            registers,
            scratch,
            None::<&NoSeat>,
            &mut || poll(),
        )
    }

    /// The code of `subject`'s form (V8 `RegExpImpl::Compile` with the subject as the
    /// sample, then `Assemble` with a `BytecodeGenerator`).
    fn build(&self, subject: Subject<'_>) -> Result<Built, Error> {
        with_arena(|arena| self.build_in(arena, subject))
    }

    fn build_in(&self, arena: &Arena, subject: Subject<'_>) -> Result<Built, Error> {
        let one_byte = subject.form() == ONE_BYTE;
        let pattern = self.source.parse(self.flags, arena)?;
        let options = CompileOptions::for_source(one_byte, self.source.len());
        let program = compile(&pattern, self.flags, options, arena)?;
        let frequencies = match subject {
            Subject::Latin1(units) => FrequencyCollator::from_latin1(units),
            Subject::Utf16(units) => FrequencyCollator::from_subject(units),
        };
        let options = AssembleOptions {
            peephole: true,
            position_from_end: program.position_from_end(),
        };
        let code = program.assemble(&frequencies, options)?;
        // Self-generated code is verified in debug builds; release relies on test coverage
        // and the interpreter's bounds-checked reads.
        #[cfg(debug_assertions)]
        if interpreter::verify(&code).is_err() {
            return Err(Error::TooLarge);
        }
        let filters = if one_byte {
            program.quick_check_filters()
        } else {
            QuickCheckFilters::default()
        };
        let mut ops = decode(&code, arena);
        ops.searches = program.has_search_prefix() && program.position_from_end().is_none();
        Ok(Built {
            #[cfg(test)]
            code: code.into_owned(),
            ops,
            filters,
            heat: Cell::new(0),
            hot: OnceCell::new(),
        })
    }
}

/// A pattern that is ready for subjects of one form ([`Regex::made`]). Each `start` is in the
/// subject, and the subject has the form that the caller asked for.
#[derive(Clone, Copy, Debug)]
pub struct Made<'a>(Kind<'a>);

#[derive(Clone, Copy, Debug)]
enum Kind<'a> {
    /// Made code.
    Code(&'a Regex, &'a Built),
    /// Plain text: a text search.
    Text(&'a Atom),
}

impl Made<'_> {
    /// Whether no match can start at `start` for a pattern that matches there or nowhere: a look at
    /// the first units. False says nothing.
    #[inline(always)]
    #[must_use]
    pub fn rejects(self, subject: Subject<'_>, start: usize) -> bool {
        match (self.0, subject) {
            (Kind::Code(_, built), Subject::Latin1(units)) => {
                quick_check_rejects(&built.filters, units, start)
            }
            _ => false,
        }
    }

    /// The matches from `start` on, one after the other: `each` gets the registers of a match, as
    /// [`Regex::exec_registers`] leaves them, and says where the next exec starts, in the subject, or
    /// `None` to stop. The answer is how the last exec ended: a match only if `each` stopped. `each`
    /// can put another buffer in `registers`. `seat` is asked first, if there is one. As with
    /// [`Regex::exec_registers`], the caller polled.
    #[expect(
        clippy::too_many_arguments,
        reason = "one exec, its buffers and its two callbacks: a struct would be made for each call"
    )]
    #[inline(always)]
    pub fn exec_each<S: Seat, P: FnMut() -> bool>(
        self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        seat: Option<&S>,
        poll: &mut P,
        mut each: impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Outcome {
        let mut start = start;
        let (words, built) = match self.0 {
            // V8 CopyToOutputRegisters: the first 2 * (captures + 1) registers.
            Kind::Code(regex, built) => (2 * (regex.capture_count() + 1), built),
            Kind::Text(atom) => loop {
                let end = atom.exec(subject, start, registers, poll);
                if end != Outcome::Match {
                    return end;
                }
                match each(registers) {
                    Some(next) => start = next,
                    None => return end,
                }
            },
        };
        if let Some(seat) = seat {
            let stack = &mut scratch.native;
            let mut next = start;
            let mut each = |registers: &mut Vec<i32>| {
                registers.truncate(words);
                let to = each(registers);
                next = to.unwrap_or(next);
                to
            };
            let ops = &built.ops;
            if let Some(end) = seat.exec(ops, subject, start, registers, stack, poll, &mut each) {
                return end;
            }
            // The interpreter runs the exec that the seat gave back.
            start = next;
        }
        loop {
            // With a seat, machine code comes soon. And some hot programs stay as they are.
            let steps = seat.is_some() || matches!(built.hot.get(), Some(None));
            let end = if steps {
                built.interpret(subject, start, registers, &mut scratch.stack, poll)
            } else {
                built.run(subject, start, registers, scratch, poll)
            };
            if end != Outcome::Match {
                return end;
            }
            registers.truncate(words);
            match each(registers) {
                Some(next) => start = next,
                None => return end,
            }
        }
    }

    /// One exec ([`Regex::exec_registers`], or with a `seat` [`Regex::exec_registers_with`]).
    #[inline(always)]
    pub fn exec<S: Seat, P: FnMut() -> bool>(
        self,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        scratch: &mut Scratch,
        seat: Option<&S>,
        poll: &mut P,
    ) -> Outcome {
        self.exec_each(subject, start, registers, scratch, seat, poll, |_| None)
    }
}

/// V8 `RegExpData::QuickCheckRejects`: true when no match can start at `index`.
#[inline(always)]
pub(crate) fn quick_check_rejects(
    filters: &QuickCheckFilters,
    subject: &[u8],
    index: usize,
) -> bool {
    debug_assert!(index <= subject.len());
    let remaining = subject.len() - index;
    // The mask compares four characters at once: it needs four left.
    if let Some((mask, value)) = filters.mask_value
        && remaining >= 4
    {
        let chars = u32::from_le_bytes([
            subject[index],
            subject[index + 1],
            subject[index + 2],
            subject[index + 3],
        ]);
        if chars & mask != value {
            return true;
        }
    }
    if remaining == 0 {
        return false;
    }
    // A set bit: no match starts with this character.
    filters.reject_bitset.is_some_and(|bits| {
        let c = usize::from(subject[index]);
        bits[c / 32] >> (c % 32) & 1 != 0
    })
}
