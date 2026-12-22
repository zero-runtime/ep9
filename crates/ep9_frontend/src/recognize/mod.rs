//! The recognizer (H04, stage 1 of the pre-parser): one pass over an eval text that proves its
//! function bodies valid and gives what function 0's code needs to know of them. No tree.
//!
//! ```text
//! eval text --recognize()--> NotSure ------------------------------> the full path (eval.rs)
//!                  |
//!                  +--> Recognized: per skipped body its range, its "use strict", its free names
//!                          |
//!                          v
//!              skeleton::build: the text with spaces for the skipped bodies (same length)
//!                          |
//!                          v
//!              oxc, oxc_semantic, scope pass (+ the facts, scope/collect.rs inject_facts),
//!              lazy unit: function 0 and stubs of the functions outside the skipped bodies
//! ```
//!
//! A **skipped body** is the body of a function that is no arrow function and stands in no other
//! skipped body: every function of the top level, also in arrow functions, parameter lists and
//! computed keys there, and every member of a class or object literal there. An **eager** body is
//! none, but the functions right in it can have one: the body of a function literal that is
//! probably called at once (after a `(` or an operator like `!`, or an argument of a call of
//! such a literal; V8 has the same hints), and of the function that [`recognize_one`] is about.
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | R1 | Two answers only. `Ok`: every skipped body is certainly valid. `Err(NotSure)`: anything else. It never reports an error | Every error, its message and its position come from the full path |
//! | R2 | It refuses each construct that it does not know in full ([`Reason`]), in sloppy and in strict code alike | The accept set must be a subset of the full path's; the tests check it against the full path on the corpus and on changed texts (`tests.rs`) |
//! | R3 | The free names of a body are exact, not a superset | A name too many gives function 0 another context layout than the eager unit has (H04-Q2) |
//! | R4 | oxc still checks all that is outside the skipped bodies | It parses the skeleton. The regex literals there have the check of `regex_check.rs` from here |
//! | R5 | Linear time: a hash probe bound, a bound on the reference visits, one scan for arrow heads | The text is input of a program |
//! | R6 | Recursion of at most [`MAX_NEST`] levels, as many nested groups and classes in a regex literal, and an upper bound of the AST height of at most [`MAX_HEIGHT`] | An accepted text must pass the depth caps of the full path at the first call. `AST_CAP` holds by the bound. Layer 0 can count such a text as too deep (statements side by side), so there the recognizer decides (`eval.rs` `recognized`) |
//!
//! `lex.rs` tokens, `expr.rs` and `stmt.rs` the grammar, `names.rs` scopes and references,
//! `skeleton.rs` the text for oxc, `oracle.rs` the same facts from the full analysis.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use oxc_allocator::Allocator;

use self::lex::{ArrowScan, Lexer};
use self::names::{NameId, Names};
use crate::regex_check::Literals;

mod expr;
mod lex;
mod names;
#[cfg(any(test, debug_assertions))]
pub(crate) mod oracle;
pub(crate) mod skeleton;
mod stmt;
#[cfg(test)]
pub(crate) mod tests;

static ON: AtomicBool = AtomicBool::new(true);

/// Whether lazy eval texts go through the recognizer first (`--eval-recognizer`; on from the
/// start). Off: each one takes the full path, as before the recognizer. For the whole process.
pub fn set_eval_recognizer(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// [`set_eval_recognizer`]'s value; a test can switch it off for its own thread.
pub(crate) fn is_on() -> bool {
    #[cfg(test)]
    if OFF_HERE.get() {
        return false;
    }
    ON.load(Ordering::Relaxed)
}

#[cfg(test)]
std::thread_local! {
    /// Off for the lazy texts that this thread compiles: the tests of the full lazy path.
    pub(crate) static OFF_HERE: Cell<bool> = const { Cell::new(false) };
}

/// The most recursion steps of the parser: statements, assignment expressions, unary operands,
/// patterns, classes. A text of real code has about 60. Also the most nested groups and classes of
/// a regex literal; real code has about 14.
const MAX_NEST: u32 = 200;

/// The highest bound of the AST height that is accepted. Each recursion step counts
/// [`STEP_HEIGHT`], each operator, call and member access of a chain 1. `AST_CAP` of the full path
/// is 10 times larger.
pub(crate) const MAX_HEIGHT: u32 = 2_000;

/// AST levels of one recursion step. The longest way from one step to the next has 6 levels
/// (expression, class, class body, method, function, function body).
const STEP_HEIGHT: u32 = 8;

/// What a skipped body uses of its function. Only [`HOME_OBJECT`] matters for function 0; the
/// others are for the arrow functions that a later stage skips.
pub(crate) const HOME_OBJECT: u8 = 1 << 0;
pub(crate) const THIS: u8 = 1 << 1;
pub(crate) const ARGUMENTS: u8 = 1 << 2;
pub(crate) const NEW_TARGET: u8 = 1 << 3;
pub(crate) const SUPER_CALL: u8 = 1 << 4;

/// One skipped body. Offsets are bytes of the text.
#[derive(Clone, Debug)]
pub(crate) struct FnFacts {
    /// The `{` of the body.
    pub(crate) body_open: u32,
    /// Its `}`.
    pub(crate) body_close: u32,
    /// The skeleton keeps the text up to here: the byte after the `{`, or the end of the
    /// directives when one is `"use strict"`.
    pub(crate) keep_to: u32,
    /// [`HOME_OBJECT`] and the others: used by the body, also in arrow functions in it.
    pub(crate) uses: u8,
    /// The names that the body reads or writes and that neither it nor its function declares, in
    /// [`Recognized::free`].
    pub(crate) free: core::ops::Range<u32>,
}

/// The facts of a text whose skipped bodies are all valid.
#[derive(Debug)]
pub(crate) struct Recognized {
    /// In the order of the text, which is the order in which the scope pass meets them.
    pub(crate) functions: Vec<FnFacts>,
    /// The functions that compile together with the code around them, in the order of the text:
    /// the `{` of an eager body, or the start of an arrow function.
    pub(crate) eager: Vec<u32>,
    /// All lists of free names, back to back: where the text has the name, and its length.
    free: Vec<(u32, u32)>,
}

impl Recognized {
    /// Whether the function whose body starts at `at` (an arrow function: that starts at `at`)
    /// compiles together with the code around it.
    pub(crate) fn is_eager(&self, at: u32) -> bool {
        self.eager.binary_search(&at).is_ok()
    }

    /// The free names of `f`, each one once.
    fn free<'t>(&'t self, text: &'t str, f: &FnFacts) -> impl Iterator<Item = &'t str> + use<'t> {
        self.free[f.free.start as usize..f.free.end as usize]
            .iter()
            .map(|&(start, len)| &text[start as usize..(start + len) as usize])
    }
}

/// The facts for the scope pass over the AST of the skeleton: it takes them body by body, in the
/// order of the text.
pub(crate) struct Skipped<'t> {
    /// The eval text, not the skeleton.
    pub(crate) text: &'t str,
    facts: &'t Recognized,
    next: Cell<usize>,
    /// The first fact that is not taken.
    end: usize,
}

impl<'t> Skipped<'t> {
    pub(crate) fn new(text: &'t str, facts: &'t Recognized) -> Self {
        Self::part(text, facts, 0..u32::MAX)
    }

    /// The bodies in the range `part` of the text: the scope pass sees that part of the AST only.
    pub(crate) fn part(text: &'t str, facts: &'t Recognized, part: core::ops::Range<u32>) -> Self {
        let before = |at: u32| facts.functions.partition_point(|f| f.body_open < at);
        Self {
            text,
            facts,
            next: Cell::new(before(part.start)),
            end: before(part.end),
        }
    }

    /// The facts of the body whose `{` is at `body_open`. `None`: an eager body, or the AST has
    /// another order of bodies than the text, and then [`Skipped::all_taken`] is false from then
    /// on.
    pub(crate) fn take(&self, body_open: u32) -> Option<&'t FnFacts> {
        if self.facts.is_eager(body_open) {
            return None;
        }
        let f = self.facts.functions.get(self.next.get());
        let f = f.filter(|f| f.body_open == body_open);
        self.next.set(f.map_or(usize::MAX, |_| self.next.get() + 1));
        f
    }

    /// The free names of `f`, each one once.
    pub(crate) fn free(&self, f: &FnFacts) -> impl Iterator<Item = &'t str> + use<'t> {
        self.facts.free(self.text, f)
    }

    /// Each body of the text was taken, and no other one was asked for.
    pub(crate) fn all_taken(&self) -> bool {
        self.next.get() == self.end
    }
}

/// Why a text takes the full path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Reason {
    /// A token that is no token, or one that is rare.
    Lex,
    /// No rule takes the token.
    Syntax,
    // Constructs that the recognizer does not take.
    With,
    DirectEval,
    SloppyBlockFunction,
    ClassField,
    PrivateName,
    StaticBlock,
    Async,
    Await,
    /// A word that is a name in some sloppy code only (`let`, `static`, `yield`, `public`, ..).
    ReservedName,
    /// `eval` or `arguments` as a binding or as the target of an assignment.
    EvalOrArguments,
    IdentifierEscape,
    NonAscii,
    HtmlComment,
    Hashbang,
    ModuleSyntax,
    LegacyOctal,
    Separator,
    BigInt,
    OptionalChain,
    Nullish,
    LogicalAssign,
    DeleteName,
    // Early errors, or what is near one.
    Target,
    DuplicateProto,
    CoverInit,
    Parameters,
    Redeclare,
    /// Valid, but not for oxc in each case (`names.rs`, `declare_vars`).
    VarAfterFunction,
    Label,
    Jump,
    Yield,
    Super,
    NewTarget,
    Regex,
    TemplateEscape,
    UnaryPower,
    ClassElement,
    // Bounds.
    Depth,
    Work,
    HashProbe,
    Stack,
}

/// The text takes the full path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotSure {
    pub(crate) why: Reason,
    /// Near this byte.
    pub(crate) at: u32,
}

/// The parser stops; [`Parser::why`] has the reason.
#[derive(Clone, Copy, Debug)]
struct Stop;

type Gram<X = ()> = Result<X, Stop>;

/// The state of the function around the parser. A nested function saves it and sets its own.
#[derive(Clone, Copy)]
struct Context {
    strict: bool,
    /// `yield` is an operator.
    generator: bool,
    /// `return` has a function.
    returns: bool,
    new_target: bool,
    super_property: bool,
    super_call: bool,
    in_loop: bool,
    in_switch: bool,
    /// The code compiles with the unit: a hint counts here ([`Recognized::eager`]).
    compiled: bool,
    /// The labels of this function start here in [`Parser::labels`].
    labels: u32,
    /// [`FnFacts::uses`] of the nearest function that is no arrow function.
    uses: u8,
}

struct Label {
    name: NameId,
    /// It labels a loop: `continue` may name it.
    looped: bool,
}

struct Parser<'s> {
    lx: Lexer<'s>,
    names: Names<'s>,
    arrows: ArrowScan,
    cx: Context,
    labels: Vec<Label>,
    /// Inside a skipped body.
    skipping: bool,
    /// A function whose first token is before this offset is the one of [`recognize_one`], or
    /// stands around it.
    goal: u32,
    /// The function literal that starts here is probably called at once.
    hint: u32,
    /// The last primary expression was such a literal.
    hinted: bool,
    /// The open parameter list names one parameter twice.
    repeats: bool,
    nest: u32,
    /// An upper bound of the AST height of what the open recursion step has parsed.
    height: u32,
    functions: Vec<FnFacts>,
    eager: Vec<u32>,
    free: Vec<NameId>,
    text: &'s str,
    literals: Literals,
    /// For the regex literals.
    arena: Option<Allocator>,
    regexes: u32,
    why: Option<(Reason, u32)>,
}

/// Proves the function bodies of the eval text `text` valid and gives the facts of the skipped
/// ones.
///
/// Run it on a thread with a stack limit (`l1.rs`): the front-end worker.
///
/// # Errors
///
/// [`NotSure`]: the text has an error, or something that the recognizer does not know.
pub(crate) fn recognize(text: &str) -> Result<Recognized, NotSure> {
    recognize_one(text, 0, Literals::Unknown)
}

/// [`recognize`] for a text around one function that is to compile (`one.rs`): each function,
/// method or class constructor (by its class) that starts before `goal` has an eager body.
/// `literals`: what is known of the regex literals of `text`.
///
/// # Errors
///
/// As [`recognize`].
pub(crate) fn recognize_one(
    text: &str,
    goal: u32,
    literals: Literals,
) -> Result<Recognized, NotSure> {
    if text.len() > (u32::MAX / 4) as usize {
        return Err(NotSure {
            why: Reason::Work,
            at: 0,
        });
    }
    let mut p = Parser {
        lx: Lexer::new(text),
        names: Names::new(text),
        arrows: ArrowScan::default(),
        cx: Context {
            strict: false,
            generator: false,
            returns: false,
            new_target: false,
            super_property: false,
            super_call: false,
            in_loop: false,
            in_switch: false,
            compiled: true,
            labels: 0,
            uses: 0,
        },
        labels: Vec::new(),
        skipping: false,
        goal,
        hint: u32::MAX,
        hinted: false,
        repeats: false,
        nest: 0,
        height: 0,
        functions: Vec::new(),
        eager: Vec::new(),
        free: Vec::new(),
        text,
        literals,
        arena: None,
        regexes: 0,
        why: None,
    };
    match p.program() {
        Ok(()) => {
            let names = &p.names;
            Ok(Recognized {
                free: p.free.iter().map(|&n| names.range(n)).collect(),
                functions: p.functions,
                eager: p.eager,
            })
        }
        Err(Stop) => {
            // The lexer's error came first.
            let (why, at) = p.lx.bad.or(p.why).unwrap_or((Reason::Syntax, p.lx.start));
            Err(NotSure { why, at })
        }
    }
}

impl Parser<'_> {
    #[cold]
    #[inline(never)]
    fn fail<X>(&mut self, why: Reason) -> Gram<X> {
        if self.why.is_none() {
            self.why = Some((why, self.lx.start));
        }
        Err(Stop)
    }

    /// The token fits no rule: a name that the recognizer refuses, or a syntax error.
    #[cold]
    #[inline(never)]
    fn unexpected<X>(&mut self) -> Gram<X> {
        let why = match self.lx.kind {
            lex::T::Async => Reason::Async,
            lex::T::Await => Reason::Await,
            lex::T::Yield => Reason::Yield,
            lex::T::Let | lex::T::Static | lex::T::Reserved => Reason::ReservedName,
            lex::T::Import | lex::T::Export => Reason::ModuleSyntax,
            lex::T::Super => Reason::Super,
            _ => Reason::Syntax,
        };
        self.fail(why)
    }

    /// The result of a rule of `names.rs`.
    #[inline(always)]
    fn named<X>(&mut self, r: Result<X, Reason>) -> Gram<X> {
        match r {
            Ok(x) => Ok(x),
            Err(why) => self.fail(why),
        }
    }

    /// The body of the function literal that starts at `start` is eager.
    #[inline]
    fn is_eager(&self, start: u32) -> bool {
        !self.skipping && (start < self.goal || (start == self.hint && self.cx.compiled))
    }

    #[inline(always)]
    fn expect(&mut self, kind: lex::T) -> Gram {
        if self.lx.kind != kind {
            return self.unexpected();
        }
        self.lx.next();
        Ok(())
    }

    /// One recursion step deeper. Give the result to [`Parser::leave`].
    #[inline(always)]
    fn enter(&mut self) -> Gram<u32> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.fail(Reason::Depth);
        }
        if crate::l1::backstop(self.nest) {
            return self.fail(Reason::Stack);
        }
        Ok(core::mem::replace(&mut self.height, 0))
    }

    /// The end of the step: the parts of the step around it have `around`.
    #[inline(always)]
    fn leave(&mut self, around: u32) -> Gram {
        self.nest -= 1;
        self.height = around.max(self.height + STEP_HEIGHT);
        if self.height > MAX_HEIGHT {
            return self.fail(Reason::Depth);
        }
        Ok(())
    }
}
