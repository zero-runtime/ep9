//! RX1 as the RegExp backend (lane L9, RX1 step 5 PR 2; H27): `impl ep9_regexp::Backend` for
//! the irregexp port (`ep9_rx1::Regex`), behind the ep9_vm feature `rx1`. The feature is on
//! in every ep9 build since the RX switch (H27); with `rx0` also on, `regexp.rs` names RX0.
//!
//! ```text
//! compile(units, flags)
//!   u and v          -> "Invalid flags supplied to RegExp constructor 'uv'" (RX0's text)
//!   the flag bits    -> ep9_rx1::Flags (the same bits, d = bit 0 ... y = bit 7; a const check)
//!   Regex::new       -> Err(e): "Invalid regular expression: /<source>/<flags>: <V8 text>"
//! exec(program, input, start, caps, scratch, poll)
//!   UTF-16, u or v, 0 < start < length, a trail at start after a lead
//!                    -> start - 1 (a search inside a surrogate pair starts at the pair)
//!   Regex::exec      -> Match / NoMatch / Interrupted / StackOverflow / TooLarge
//! ```
//!
//! The start rule holds for every Unicode-mode program, as in RX0: the RX1 code steps back to
//! a lead surrogate only with `g` or `y` (V8 `ShouldOptionallyStepBackToLeadSurrogate`), but
//! `@@split` runs a searcher without `y` at any index and relies on the `Cx::regexp_exec`
//! rule that a Unicode-mode search inside a pair starts at the pair. With `g` or `y` the code
//! then finds a lead at the start and does not step again.
//!
//! Layout: [`Rx1Scratch`] has the size and the alignment of `ep9_regexp::Rx0Scratch` (two
//! const checks), so `regexp::ProgramTable` and `Runtime` keep their layout with the feature
//! on, and the flip changes no handler. The program (`ep9_rx1::Regex`) is behind the `Rc` of
//! `regexp::Compiled`, in Rust heap memory, never in `Runtime`.
//!
//! Machine code (RX2, `ep9_rx2`; the feature `rx2`, which `ep9_tier` turns on): in an isolate with
//! a tier table (`Rx1Scratch::arm`) a hot program gets machine code for each subject form, and
//! `exec_regs` asks for it first. The code is part of [`Rx1Program`], so it dies with the program:
//! when the GC frees the last RegExp object with it and the caches let it go. Its memory goes back
//! to the isolate's `ep9_rx2::Isolate`. When that memory is full, a hot program with no code asks
//! for a GC: its exec ends as interrupted, `regexp::stopped` runs the GC, and the exec runs again.
//! With no tier table (T0) one test of a null pointer is all.
//!
//! Native stack: the interpreter is a flat loop, but the parser, the node compile and the
//! code generator recurse (groups at most `ep9_rx1::MAX_NESTING` deep, the code generator at
//! most 100 levels). `regexp.rs` calls [`native_stack_ok`] before each compile and before
//! each exec that makes code (the first exec of a subject form; an exec of code made before
//! is a flat loop, as with RX0): it asks for [`RX1_NATIVE_NEED`] bytes above
//! `Runtime::native_limit`, else the RangeError "Maximum call stack size exceeded". The probe
//! test `rx1_native_need_covers_the_deepest_patterns` (`tests/regexp_rx1.rs`) measures the
//! deepest compile and checks both values.

use core::mem::{align_of, size_of};

use ep9_regexp::{Backend, ExecResult, Flags, Input, Rx0Scratch, Span, SyntaxErr};
use ep9_rx1::interpreter::native::{NoSeat, Seat};
use ep9_rx1::{Outcome, Regex, Subject};

use crate::regexp::Poll;
use crate::regexp::ready::Ended;
use crate::runtime::Runtime;

/// The RX1 backend: the irregexp port (`ep9_rx1`), parsed and node-compiled at
/// [`Backend::compile`], the code of each subject form made at its first exec, run by the
/// bytecode interpreter.
#[derive(Debug)]
pub(crate) enum Rx1 {}

// The two flag types share one bit order (the bytecode's `CreateRegExpLiteral` operand), so
// the VM passes the same byte to RX0 and RX1.
const _: () = {
    let pairs = [
        (
            Flags::HAS_INDICES.bits(),
            ep9_rx1::Flags::HAS_INDICES.bits(),
        ),
        (Flags::GLOBAL.bits(), ep9_rx1::Flags::GLOBAL.bits()),
        (
            Flags::IGNORE_CASE.bits(),
            ep9_rx1::Flags::IGNORE_CASE.bits(),
        ),
        (Flags::MULTILINE.bits(), ep9_rx1::Flags::MULTILINE.bits()),
        (Flags::DOT_ALL.bits(), ep9_rx1::Flags::DOT_ALL.bits()),
        (Flags::UNICODE.bits(), ep9_rx1::Flags::UNICODE.bits()),
        (
            Flags::UNICODE_SETS.bits(),
            ep9_rx1::Flags::UNICODE_SETS.bits(),
        ),
        (Flags::STICKY.bits(), ep9_rx1::Flags::STICKY.bits()),
    ];
    let mut i = 0;
    while i < pairs.len() {
        assert!(pairs[i].0 == pairs[i].1, "one flag bit order");
        i += 1;
    }
};

/// The words of `Rx0Scratch` after the one word of the box: [`Rx1Scratch`] pads to its size.
const PAD_WORDS: usize = size_of::<Rx0Scratch>() / size_of::<usize>() - 1;

/// A program of [`Rx1`], and the machine code of its two forms (RX2).
#[derive(Debug)]
pub(crate) struct Rx1Program {
    regex: Regex,
    /// Empty until the program is hot in an isolate with RX2.
    #[cfg(feature = "rx2")]
    native: ep9_rx2::Native,
}

impl core::ops::Deref for Rx1Program {
    type Target = Regex;

    #[inline(always)]
    fn deref(&self) -> &Regex {
        &self.regex
    }
}

/// The words of [`Rx1Scratch`] for RX2.
const NATIVE_WORDS: usize = cfg!(feature = "rx2") as usize;

/// The memory of [`Rx1`] execs: the registers and the backtrack stack of `ep9_rx1::Scratch`,
/// boxed and made at the first exec, then padded to the size of `ep9_regexp::Rx0Scratch` (the
/// module doc, "Layout"). Rust memory, no Value; the backtrack stack keeps at most
/// `ep9_rx1::interpreter::KEEP_BYTES` after an exec.
#[derive(Debug)]
pub(crate) struct Rx1Scratch {
    /// `None` until the first exec of the isolate.
    memory: Option<Box<ep9_rx1::Scratch>>,
    /// RX2: the code memory of the isolate, if it makes machine code ([`Rx1Scratch::arm`]).
    #[cfg(feature = "rx2")]
    native: Option<Box<ep9_rx2::Isolate>>,
    /// Padding only, never read.
    _pad: [usize; PAD_WORDS - NATIVE_WORDS],
}

impl Rx1Scratch {
    /// Each program gets the fused form of the interpreter at its first exec from now on.
    pub(crate) fn fuse_at_once(&mut self) {
        self.memory.get_or_insert_with(Box::default).fuse_at_once();
    }
}

#[cfg(feature = "rx2")]
impl Rx1Scratch {
    /// Hot programs get machine code from now on; `forced`: each one at its first exec.
    pub(crate) fn arm(&mut self, forced: bool) {
        self.native = Some(Box::new(ep9_rx2::Isolate::new(forced)));
    }

    /// Whether a hot program found no room for its code and asks for a GC; yes once for each request.
    pub(crate) fn take_gc_request(&self) -> bool {
        let native = self.native.as_deref();
        native.is_some_and(ep9_rx2::Isolate::take_gc_request)
    }

    /// Whether the code memory is full.
    pub(crate) fn is_full(&self) -> bool {
        self.native
            .as_deref()
            .is_some_and(ep9_rx2::Isolate::is_full)
    }

    /// The counts of RX2, if it is on.
    #[cfg(any(test, feature = "fastdiff-hits"))]
    pub(crate) fn native_stats(&self) -> Option<ep9_rx2::Stats> {
        self.native.as_deref().map(ep9_rx2::Isolate::stats)
    }
}

impl Default for Rx1Scratch {
    fn default() -> Rx1Scratch {
        Rx1Scratch {
            memory: None,
            #[cfg(feature = "rx2")]
            native: None,
            _pad: [0; PAD_WORDS - NATIVE_WORDS],
        }
    }
}

const _: () = assert!(size_of::<Rx1Scratch>() == size_of::<Rx0Scratch>());
const _: () = assert!(align_of::<Rx1Scratch>() == align_of::<Rx0Scratch>());

/// The native stack that an RX1 compile, or an exec that makes code, may use, in bytes, in a
/// debug build (larger frames). The probe test (`rx1_native_need_covers_the_deepest_patterns`)
/// measures the deepest parse, node compile, code generation and drop: about 1.46 MB on arm64
/// (`alt3-captures`, a capturing group of 4 alternatives under `*`, 255 deep). This value plus
/// the 512 KiB that `isolate::margin_for` keeps below `native_limit` on a debug thread of 1 MiB
/// or more holds it, with 64 KiB to spare. A debug-only limit: a value above about 1.3 MiB
/// would stop every RegExp compile on the 2 MiB threads of the debug tests, and on a debug
/// thread under 1 MiB the margin is only 128 to 256 KiB.
#[cfg(debug_assertions)]
pub(crate) const RX1_NATIVE_NEED: usize = 1 << 20;
/// The native stack that an RX1 compile, or an exec that makes code, may use, in bytes, in a
/// release build: more than the deepest of the probe test on Windows x64 MSVC, 800,390 B
/// (`alt-captures /v`), and ep9-arm64, 643,364 B (`alt-stars`), with room for other targets.
#[cfg(not(debug_assertions))]
pub(crate) const RX1_NATIVE_NEED: usize = 1 << 20;

/// True when the native stack has [`RX1_NATIVE_NEED`] bytes above `Runtime::native_limit`:
/// an RX1 compile, or an exec that makes code, may run here. Reads the stack pointer and the
/// limit only.
#[inline]
pub(crate) fn native_stack_ok(rt: &Runtime) -> bool {
    ep9_platform::stack_pointer() > rt.native_limit + RX1_NATIVE_NEED
}

fn is_lead(u: u16) -> bool {
    (0xd800..=0xdbff).contains(&u)
}

fn is_trail(u: u16) -> bool {
    (0xdc00..=0xdfff).contains(&u)
}

impl Backend for Rx1 {
    type Program = Rx1Program;
    type Scratch = Rx1Scratch;

    fn compile(pattern: &[u16], flags: Flags) -> Result<Rx1Program, SyntaxErr> {
        if flags.contains(Flags::UNICODE.union(Flags::UNICODE_SETS)) {
            // RegExpInitialize step 11 (ECMA-262 22.2.3.3): u and v together; RX0's text.
            return Err(SyntaxErr {
                message: format!(
                    "Invalid flags supplied to RegExp constructor '{}'",
                    flags.to_letters()
                ),
            });
        }
        match Regex::new(pattern, ep9_rx1::Flags::from_bits(flags.bits())) {
            Ok(regex) => Ok(Rx1Program {
                regex,
                #[cfg(feature = "rx2")]
                native: ep9_rx2::Native::default(),
            }),
            Err(e) => Err(SyntaxErr {
                message: format!(
                    "Invalid regular expression: /{}/{}: {}",
                    String::from_utf16_lossy(pattern),
                    flags.to_letters(),
                    e.text()
                ),
            }),
        }
    }

    fn exec(
        program: &Rx1Program,
        input: Input<'_>,
        start: usize,
        caps: &mut Vec<Option<Span>>,
        scratch: &mut Rx1Scratch,
        poll: &mut dyn FnMut() -> bool,
    ) -> ExecResult {
        let (subject, start) = subject_of(program, input, start);
        let memory = scratch.memory.get_or_insert_with(Box::default);
        result_of(program.exec(subject, start, caps, memory, poll))
    }

    #[inline]
    fn exec_regs(
        program: &Rx1Program,
        input: Input<'_>,
        start: usize,
        regs: &mut Vec<i32>,
        scratch: &mut Rx1Scratch,
        poll: &mut dyn FnMut() -> bool,
    ) -> ExecResult {
        #[cfg(feature = "rx2")]
        if scratch.native.is_some() {
            return exec_native(program, input, start, regs, scratch, poll);
        }
        let (subject, start) = subject_of(program, input, start);
        let memory = scratch.memory.get_or_insert_with(Box::default);
        result_of(program.exec_registers(subject, start, regs, memory, poll))
    }
}

/// [`Backend::exec_regs`] in an isolate with RX2: the machine code of the program, or the
/// interpreter. Out of line and with the same arguments, so that with T0 the one more thing in
/// `exec_regs` is a load and a branch.
#[cfg(feature = "rx2")]
#[inline(never)]
fn exec_native(
    program: &Rx1Program,
    input: Input<'_>,
    start: usize,
    regs: &mut Vec<i32>,
    scratch: &mut Rx1Scratch,
    poll: &mut dyn FnMut() -> bool,
) -> ExecResult {
    let (subject, start) = subject_of(program, input, start);
    let memory = scratch.memory.get_or_insert_with(Box::default);
    let isolate = scratch.native.as_deref().expect("RX2 is on");
    let native = &program.native;
    let seat = ep9_rx2::Exec { isolate, native };
    result_of(program.exec_registers_with(subject, start, regs, memory, Some(&seat), poll))
}

/// The code of a program for a subject. (Not a part of [`Ready`]: many execs end with
/// [`Made::rejects`], and need no memory of the isolate.)
pub(crate) struct Made<'a> {
    made: ep9_rx1::Made<'a>,
    program: &'a Rx1Program,
    subject: Subject<'a>,
}

impl<'a> Made<'a> {
    /// `None` if code must be made first (that recurses, so it needs the test of the native stack).
    #[inline(always)]
    pub(crate) fn of(program: &'a Rx1Program, input: Input<'a>) -> Option<Made<'a>> {
        let subject = match input {
            Input::Latin1(units) => Subject::Latin1(units),
            Input::Utf16(units) => Subject::Utf16(units),
        };
        Some(Made {
            made: program.made(subject)?,
            program,
            subject,
        })
    }

    /// Whether the first units say that the exec from `start`, which is in the subject or its end,
    /// finds no match. False says nothing.
    #[inline(always)]
    pub(crate) fn rejects(&self, start: usize) -> bool {
        self.made.rejects(self.subject, start)
    }

    /// `None` if this is the first exec of the isolate.
    #[inline(always)]
    pub(crate) fn with(self, scratch: &'a mut Rx1Scratch) -> Option<Ready<'a>> {
        Some(Ready {
            code: self,
            memory: scratch.memory.as_deref_mut()?,
            #[cfg(feature = "rx2")]
            native: scratch.native.as_deref(),
        })
    }
}

/// What an exec of made code runs on.
pub(crate) struct Ready<'a> {
    code: Made<'a>,
    memory: &'a mut ep9_rx1::Scratch,
    #[cfg(feature = "rx2")]
    native: Option<&'a ep9_rx2::Isolate>,
}

impl Ready<'_> {
    /// [`Backend::exec_regs`] from a `start` in the subject that [`Made::rejects`] did not reject.
    #[inline(always)]
    pub(crate) fn exec(self, start: usize, regs: &mut Vec<i32>, poll: Poll<'_>) -> Ended {
        #[cfg(feature = "rx2")]
        if let Some(isolate) = self.native {
            let native = &self.code.program.native;
            let seat = ep9_rx2::Exec { isolate, native };
            return self.run(start, regs, Some(&seat), poll);
        }
        self.run(start, regs, None::<&NoSeat>, poll)
    }

    #[inline(always)]
    fn run<S: Seat>(
        self,
        start: usize,
        regs: &mut Vec<i32>,
        seat: Option<&S>,
        poll: Poll<'_>,
    ) -> Ended {
        let (made, program, subject) = (self.code.made, self.code.program, self.code.subject);
        let start = start_of(program, subject, start);
        let poll = &mut || poll.now();
        Ended::of(made.exec(subject, start, regs, self.memory, seat, poll))
    }

    /// The matches from `start` on, one after the other (`ep9_rx1::Made::exec_each`).
    #[inline(always)]
    pub(crate) fn exec_each(
        self,
        start: usize,
        regs: &mut Vec<i32>,
        poll: Poll<'_>,
        mut each: impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Ended {
        let (made, program, subject) = (self.code.made, self.code.program, self.code.subject);
        #[cfg(feature = "rx2")]
        let seat = self.native.map(|isolate| ep9_rx2::Exec {
            isolate,
            native: &program.native,
        });
        #[cfg(not(feature = "rx2"))]
        let seat = None::<NoSeat>;
        let (start, seat) = (start_of(program, subject, start), seat.as_ref());
        let poll = &mut || poll.now();
        let each = |regs: &mut Vec<i32>| Some(start_of(program, subject, each(regs)?));
        Ended::of(made.exec_each(subject, start, regs, self.memory, seat, poll, each))
    }
}

impl Ended {
    #[inline(always)]
    fn of(outcome: Outcome) -> Ended {
        match outcome {
            Outcome::Match => Ended::Match,
            Outcome::NoMatch => Ended::NoMatch,
            _ => Ended::Other,
        }
    }
}

/// The subject of an exec and the unit it starts at (the start rule of the module doc).
#[inline]
fn subject_of<'a>(program: &Regex, input: Input<'a>, start: usize) -> (Subject<'a>, usize) {
    let subject = match input {
        Input::Latin1(units) => Subject::Latin1(units),
        Input::Utf16(units) => Subject::Utf16(units),
    };
    (subject, start_of(program, subject, start))
}

/// The unit where an exec from `start` starts (the start rule of the module doc).
#[inline(always)]
fn start_of(program: &Regex, subject: Subject<'_>, start: usize) -> usize {
    match subject {
        Subject::Latin1(_) => start,
        Subject::Utf16(units) => {
            // Unicode mode: a start inside a surrogate pair starts at the pair (V8;
            // RegExpBuiltinExec reads "the character obtained from element lastIndex",
            // ECMA-262 22.2.7.2 step 13). RX0 has the same rule.
            let inside_pair = program.flags().either_unicode()
                && start > 0
                && start < units.len()
                && is_trail(units[start])
                && is_lead(units[start - 1]);
            start - usize::from(inside_pair)
        }
    }
}

#[inline]
fn result_of(outcome: Outcome) -> ExecResult {
    match outcome {
        Outcome::Match => ExecResult::Match,
        Outcome::NoMatch => ExecResult::NoMatch,
        Outcome::Interrupted => ExecResult::Interrupted,
        Outcome::StackOverflow => ExecResult::StackOverflow,
        Outcome::TooLarge => ExecResult::TooLarge,
    }
}
