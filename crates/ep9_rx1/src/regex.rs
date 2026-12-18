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
//!                the Regex keeps only the parse
//! exec         start > length                 -> NoMatch
//!              first exec of this form        -> compile (this form) and assemble:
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

use std::cell::OnceCell;

use crate::bytecode::Code;
use crate::compiler::{
    AssembleOptions, CompileOptions, FrequencyCollator, QuickCheckFilters, compile,
};
use crate::error::Error;
use crate::flags::Flags;
use crate::interpreter::{self, BacktrackStack, Limits, Outcome};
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
}

impl Scratch {
    /// The bytes of the backtrack stack buffer (at most
    /// [`interpreter::KEEP_BYTES`] after an exec).
    #[must_use]
    pub fn stack_bytes(&self) -> usize {
        self.stack.buffer_bytes()
    }
}

/// The code of one subject form and its quick check filters.
#[derive(Debug)]
struct Built {
    code: Code,
    /// The one-byte filters (V8 `ComputeQuickCheckFilters`; empty for two-byte code).
    filters: QuickCheckFilters,
}

const ONE_BYTE: usize = 0;
const TWO_BYTE: usize = 1;

/// A compiled pattern (V8 `IrRegExpData`): the parse, and the code of each subject form,
/// made at the first exec of that form. No node graph is kept: most subjects are Latin-1,
/// so a kept two-byte graph would mostly be dead memory.
#[derive(Debug)]
pub struct Regex {
    pattern: Pattern,
    flags: Flags,
    source_length: usize,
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
        let pattern = crate::parse(source, flags).map_err(|e| e.error)?;
        if crate::compiler::may_exceed_max_registers(&pattern, source.len()) {
            compile(
                &pattern,
                flags,
                CompileOptions::for_source(false, source.len()),
            )?;
        }
        Ok(Regex {
            pattern,
            flags,
            source_length: source.len(),
            code: [OnceCell::new(), OnceCell::new()],
        })
    }

    /// The number of capturing groups (capture 0 not counted).
    #[must_use]
    pub fn capture_count(&self) -> usize {
        self.pattern.capture_count as usize
    }

    /// Each named group as (name, index), sorted by name, then by index.
    #[must_use]
    pub fn named_captures(&self) -> &[(Vec<u16>, u32)] {
        &self.pattern.named_captures
    }

    /// The flags.
    #[must_use]
    pub const fn flags(&self) -> Flags {
        self.flags
    }

    /// True when the code of this form is made (test and probe use).
    #[must_use]
    pub fn has_code(&self, one_byte: bool) -> bool {
        self.code[if one_byte { ONE_BYTE } else { TWO_BYTE }]
            .get()
            .is_some()
    }

    /// The code of one form, if made and valid (test and probe use).
    #[must_use]
    pub fn code(&self, one_byte: bool) -> Option<&Code> {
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

    /// [`Regex::exec`], with the quick check filters on or off (the test of the filters).
    pub(crate) fn exec_with(
        &self,
        subject: Subject<'_>,
        start: usize,
        out: &mut Vec<Option<(usize, usize)>>,
        scratch: &mut Scratch,
        poll: &mut dyn FnMut() -> bool,
        quick_check: bool,
    ) -> Outcome {
        out.clear();
        assert!(
            subject.len() < i32::MAX as usize,
            "a subject shorter than i32::MAX units"
        );
        // An exec that ends before the interpreter still polls once (the Backend contract).
        let mut early = |outcome| {
            if poll() {
                Outcome::Interrupted
            } else {
                outcome
            }
        };
        if start > subject.len() {
            return early(Outcome::NoMatch);
        }
        let built = match self.code[subject.form()].get_or_init(|| self.build(subject)) {
            Ok(built) => built,
            Err(_) => return early(Outcome::TooLarge),
        };
        if let Subject::Latin1(units) = subject
            && quick_check
            && quick_check_rejects(&built.filters, units, start)
        {
            return early(Outcome::NoMatch);
        }
        let Scratch { registers, stack } = scratch;
        let outcome = match subject {
            Subject::Latin1(units) => interpreter::run(
                &built.code,
                units,
                start,
                registers,
                stack,
                Limits::default(),
                poll,
            ),
            Subject::Utf16(units) => interpreter::run(
                &built.code,
                units,
                start,
                registers,
                stack,
                Limits::default(),
                poll,
            ),
        };
        stack.trim();
        if outcome == Outcome::Match {
            // V8 CopyToOutputRegisters: the first 2 * (captures + 1) registers.
            let groups = self.capture_count() + 1;
            out.extend(
                registers[..2 * groups]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&[s, e]| (s >= 0 && e >= 0).then_some((s as usize, e as usize))),
            );
        }
        outcome
    }

    /// The code of `subject`'s form (V8 `RegExpImpl::Compile` with the subject as the
    /// sample, then `Assemble` with a `BytecodeGenerator`).
    fn build(&self, subject: Subject<'_>) -> Result<Built, Error> {
        let one_byte = subject.form() == ONE_BYTE;
        let program = compile(
            &self.pattern,
            self.flags,
            CompileOptions::for_source(one_byte, self.source_length),
        )?;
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
        Ok(Built { code, filters })
    }
}

/// V8 `RegExpData::QuickCheckRejects`: true when no match can start at `index`.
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
