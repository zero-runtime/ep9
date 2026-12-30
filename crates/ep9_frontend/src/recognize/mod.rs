//! The recognizer (H04, stage 1 of the pre-parser): one pass over an eval text that proves its
//! function bodies valid and gives what function 0's code needs to know of them. No tree.
//!
//! ```text
//! eval text --recognize()--> NotSure ------------------------------> the full path (eval.rs)
//!                  |
//!                  +--> Recognized: per skipped body its range, its "use strict", its free names
//!                          |
//!                          v
//!              skeleton::with_short: the text with blanks for the skipped bodies
//!                          |
//!                          v
//!              oxc_parser, scope pass (+ the facts, scope/collect.rs inject_facts),
//!              lazy unit: function 0 and stubs of the functions outside the skipped bodies
//! ```
//!
//! A **skipped body** is the body of a function that is no arrow function and stands in no other
//! skipped body: every function of the top level, also in arrow functions, parameter lists and
//! computed keys there, and every member of a class or object literal there. An **eager** body is
//! none, but the functions right in it can have one: the body of a function literal that is
//! probably called at once (after a `(` or an operator like `!`, or an argument of a call of
//! such a literal; V8 has the same hints), and of the function that compiles alone (`one.rs`).
//!
//! The pass notes each function at every depth ([`Facts`]). What a compile needs is a walk over
//! these notes, with no look at the text: for the eval text [`Facts::program`], and for the first
//! call of any function of it [`Facts::one`]. `kept.rs` keeps the notes from the eval to the first
//! calls.
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | R1 | Two answers only. `Ok`: every skipped body is certainly valid. `Err(NotSure)`: anything else. It never reports an error | Every error, its message and its position come from the full path |
//! | R2 | It refuses each construct that it does not know in full ([`Reason`]), in sloppy and in strict code alike | The accept set must be a subset of the full path's; the tests check it against the full path on the corpus and on changed texts (`tests.rs`) |
//! | R3 | The free names of a body are exact, not a superset | A name too many gives function 0 another context layout than the eager unit has (H04-Q2) |
//! | R4 | oxc still checks all that is outside the skipped bodies | It parses the skeleton. The regex literals there have the check of `regex_check.rs` from here |
//! | R5 | Linear time: a hash probe bound, a bound on the reference visits, one scan for arrow heads. Linear memory: the names for first calls to come take at most [`room`] | The text is input of a program. A name that is used in the innermost of n functions is a free name of each of them |
//! | R6 | Recursion of at most [`MAX_NEST`] levels, as many nested groups and classes in a regex literal, and an upper bound of the AST height of at most [`MAX_HEIGHT`] | An accepted text must pass the depth caps of the full path at the first call. `AST_CAP` holds by the bound. Layer 0 can count such a text as too deep (statements side by side), so there the recognizer decides (`eval.rs` `recognized`) |
//!
//! `lex.rs` tokens, `expr.rs` and `stmt.rs` the grammar, `names.rs` scopes and references,
//! `skeleton.rs` the text for oxc, `kept.rs` the notes of the newest texts, `ahead.rs` a second pass
//! over a long text at the same time, `oracle.rs` the same facts from the full analysis.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ep9_bytecode::SourceText;
use oxc_allocator::Allocator;

use self::ahead::Ahead;
use self::lex::{ArrowScan, Lexer};
pub(crate) use self::module::Code;
use self::names::{NameId, Names};
use crate::buffers::{PVec, pvec, pvec_reserve, release_pool};
use crate::bytecodegen::LazyMode;
use crate::regex_check::Literals;

mod ahead;
mod class;
mod expr;
pub(crate) mod kept;
mod lex;
mod module;
mod names;
#[cfg(any(test, debug_assertions))]
pub(crate) mod oracle;
pub(crate) mod skeleton;
mod stmt;
#[cfg(test)]
pub(crate) mod tests;
mod units;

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
    /// [`Facts::free`].
    pub(crate) free: core::ops::Range<u32>,
}

/// One function of a text whose functions are all valid. Offsets are bytes of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node {
    /// `start..end` is the function; for a method the property, without a `static`.
    start: u32,
    end: u32,
    /// The `{` of the body; for an arrow function its start.
    at: u32,
    /// As [`FnFacts::keep_to`]; for an arrow function its [`Context::owner`].
    keep_to: u32,
    /// The start of the innermost function with no hint of a call at once: this one, or one
    /// around it. [`NO_COLD`]: all of them have the hint.
    cold: u32,
    /// The first node after the body.
    next: u32,
    /// In [`Facts::free`]: the names of [`FnFacts::free`] are `free..body_free`, and up to
    /// `all_free` are those that only the parameters use. All 3 are [`NO_LIST`]: not written.
    free: u32,
    body_free: u32,
    all_free: u32,
    /// As [`FnFacts::uses`].
    uses: u8,
    arrow: bool,
    /// The text before the parameter list (a computed key) has a [`Context::placed`].
    placed: bool,
    /// It compiles with the code around it when that compiles (`class.rs`).
    joined: bool,
}

const NO_COLD: u32 = u32::MAX;

/// [`Context::root`] in the body of a stub and, in the pass for one function, outside of that.
const LATER: u32 = u32::MAX - 1;

/// Never a place in [`Facts::free`]: the use of such a list is a panic, not an empty list.
const NO_LIST: u32 = u32::MAX;

/// A class of the text, and the node of its constructor if it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClassNode {
    start: u32,
    end: u32,
    constructor: Option<u32>,
    /// The heritage or a computed key has a [`Context::placed`].
    placed: bool,
    /// Its constructor, also a default one, compiles with it ([`Node::joined`]).
    joined: bool,
}

/// What the recognizer knows of a text that it takes: each function, at any depth.
#[derive(Debug)]
pub(crate) struct Facts {
    /// By `at`, and no two are equal. The functions of a parameter list stand before the function
    /// of the list, those of a body after it.
    nodes: Vec<Node>,
    /// By `end`.
    classes: Vec<ClassNode>,
    /// All lists of free names, back to back.
    free: Vec<NameId>,
    /// Where the text has each name, and its length.
    names: Vec<(u32, u32)>,
    /// Every function has its list of free names. False: some have none, and the compile that the
    /// pass was for ([`scan`]) does not read those.
    whole: bool,
    /// The estimate of layer 0 for the text is not above this (`units.rs`). Only from
    /// [`recognize_file`]; else 0.
    pub(crate) units: u32,
}

/// The function that compiles alone: the range that its unit has of it (H02: its source text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Goal {
    /// A function that is no constructor.
    Function(u32, u32),
    /// The constructor of the class with this range, also the one that a class gets by default.
    Class(u32, u32),
}

/// The facts of one function that compiles alone.
#[derive(Debug)]
pub(crate) struct OneFacts {
    pub(crate) inside: Recognized,
    /// Every name that the function uses from around it, in [`Facts::free`].
    free: core::ops::Range<u32>,
}

impl OneFacts {
    /// Every name that the function uses from around it, each one once. `text`: that of the facts.
    pub(crate) fn free<'t>(&'t self, text: &'t str) -> impl Iterator<Item = &'t str> + use<'t> {
        self.inside.facts.texts(text, self.free.clone())
    }
}

impl Facts {
    /// What the compile of the whole text needs. `small`: as in [`Facts::one`].
    fn program(self, small: u32) -> Recognized {
        self.bodies(
            usize::MAX,
            NO_COLD,
            0..self.nodes.len(),
            (0, small),
            Bodies::default(),
        )
        .with(Arc::new(self))
    }

    /// What the compile of `goal` alone needs. The offsets become those of a text that starts at
    /// `base` (wrapping). `None`: these are not the facts of a text with this function, or its text
    /// is not valid in every place ([`Context::placed`]), or the function compiles only with its
    /// class. `small`: the functions in `goal` with up
    /// to so many bytes compile with it. `lists`: empty.
    pub(crate) fn one(
        self: &Arc<Self>,
        goal: Goal,
        base: u32,
        small: u32,
        lists: Bodies,
    ) -> Option<OneFacts> {
        let (range, node) = match goal {
            Goal::Function(start, end) => {
                let i = self.function(start, end)?;
                if self.nodes[i as usize].placed || self.nodes[i as usize].joined {
                    return None;
                }
                (start..end, Some(i))
            }
            Goal::Class(start, end) => {
                let i = self.classes.binary_search_by_key(&end, |c| c.end).ok()?;
                let class = &self.classes[i];
                if class.start != start || class.placed || class.joined {
                    return None;
                }
                (start..end, class.constructor)
            }
        };
        let place = |at: u32| self.nodes.partition_point(|n| n.at < at);
        let part = place(range.start)..place(range.end);
        // Without a node: a default constructor, and no body of the class is seen.
        let (cold, free) = match node {
            Some(i) => {
                let n = &self.nodes[i as usize];
                (n.cold, n.free..n.all_free)
            }
            None => (range.start, 0..0),
        };
        let node = node.map_or(usize::MAX, |i| i as usize);
        Some(OneFacts {
            inside: self
                .bodies(node, cold, part, (base, small), lists)
                .with(Arc::clone(self)),
            free,
        })
    }

    /// The node of the function with this range that is no constructor.
    fn function(&self, start: u32, end: u32) -> Option<u32> {
        // The first node with an `at` in the range is the function, or in its parameter list.
        let mut i = self.nodes.partition_point(|n| n.at < start);
        loop {
            let n = self.nodes.get(i).filter(|n| n.at < end)?;
            if (n.start, n.end) == (start, end) {
                return Some(i as u32);
            }
            i = n.next as usize;
        }
    }

    /// The bodies in `part` that a compile of the node `goal` skips, and the eager ones: `goal`,
    /// and each function that is called at once by the code of an eager one. Those have the same
    /// `cold` as `goal`: no function with no hint stands between them and `goal`. So do the functions
    /// of up to `small` bytes and the [`Node::joined`] ones that stand in `goal`, or in such a one.
    /// They go to `out`, which is empty.
    fn bodies(
        &self,
        goal: usize,
        cold: u32,
        part: core::ops::Range<usize>,
        (base, small): (u32, u32),
        mut out: Bodies,
    ) -> Bodies {
        let goal_range = match self.nodes.get(goal) {
            Some(goal) => goal.start..goal.end,
            None if cold == NO_COLD => 0..u32::MAX,
            None => 0..0,
        };
        if cold == NO_COLD && part.len() > 64 {
            // Count only top-level skipped bodies (jumping over nested descendants via `n.next`)
            // so one cold function with many nested functions reserves 1 slot, not `part.len()`.
            let mut count = 0usize;
            let mut late = 0usize;
            let mut i = part.start;
            while i < part.end {
                let n = &self.nodes[i];
                let joins = (n.joined || n.end - n.start <= small)
                    && i >= late
                    && goal_range.contains(&n.start);
                if i == goal || n.cold == cold || joins {
                    i += 1;
                } else if n.arrow {
                    late = late.max(n.next as usize);
                    i += 1;
                } else {
                    count += 1;
                    i = n.next as usize;
                }
            }
            pvec_reserve(&mut out.functions, count);
        }
        // The first node after the last arrow function that is no eager one: a function in that is
        // no part of the compile.
        let mut late = 0;
        let mut i = part.start;
        while i < part.end {
            let n = &self.nodes[i];
            let joins = n.joined || n.end - n.start <= small;
            let joins = joins && i >= late && goal_range.contains(&n.start);
            if i == goal || n.cold == cold || joins {
                out.eager.push(n.at.wrapping_sub(base));
            } else if n.arrow {
                late = late.max(n.next as usize);
            } else {
                out.functions.push(FnFacts {
                    body_open: n.at.wrapping_sub(base),
                    body_close: (n.end - 1).wrapping_sub(base),
                    keep_to: n.keep_to.wrapping_sub(base),
                    uses: n.uses,
                    free: n.free..n.body_free,
                });
                i = n.next as usize;
                continue;
            }
            i += 1;
        }
        out
    }

    fn texts<'t>(
        &'t self,
        text: &'t str,
        list: core::ops::Range<u32>,
    ) -> impl Iterator<Item = &'t str> + use<'t> {
        self.free[list.start as usize..list.end as usize]
            .iter()
            .map(|&name| {
                let (start, len) = self.names[name as usize];
                &text[start as usize..(start + len) as usize]
            })
    }

    /// The bytes of `class` outside the bodies of its methods, and of other functions that are no arrow
    /// functions.
    fn outside_bodies(&self, class: &ClassNode) -> usize {
        // The nodes are in the order of `at`.
        let mut i = self.nodes.partition_point(|n| n.at < class.start);
        let mut bytes = (class.end - class.start) as usize;
        while let Some(n) = self.nodes.get(i)
            && n.at < class.end
        {
            i += 1;
            if !n.arrow {
                bytes -= (n.end - n.at) as usize;
                i = n.next as usize;
            }
        }
        bytes
    }

    /// The same facts of `text` as `other`. The ids of the names can be other ones.
    #[cfg(any(test, debug_assertions))]
    fn same(&self, other: &Self, text: &str) -> bool {
        self.nodes == other.nodes
            && self.classes == other.classes
            && self.free.len() == other.free.len()
            && self.whole == other.whole
            && self.units == other.units
            && self
                .texts(text, 0..self.free.len() as u32)
                .eq(other.texts(text, 0..other.free.len() as u32))
    }

    /// There is a function in the text.
    pub(crate) fn has_functions(&self) -> bool {
        !self.nodes.is_empty()
    }

    /// No room for more notes.
    fn shrink(&mut self) {
        self.nodes.shrink_to_fit();
        self.classes.shrink_to_fit();
        self.free.shrink_to_fit();
        self.names.shrink_to_fit();
    }

    /// The bytes that the notes take.
    fn size(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>()
            + self.classes.capacity() * size_of::<ClassNode>()
            + self.free.capacity() * size_of::<NameId>()
            + self.names.capacity() * size_of::<(u32, u32)>()
    }
}

/// What [`Facts::bodies`] gives.
pub(crate) struct Bodies {
    functions: PVec<FnFacts>,
    eager: Vec<u32>,
}

impl Default for Bodies {
    fn default() -> Self {
        Self {
            functions: pvec(),
            eager: Vec::new(),
        }
    }
}

impl Bodies {
    pub(crate) fn buffer_bytes(&self) -> usize {
        self.functions.capacity() * size_of::<FnFacts>() + self.eager.capacity() * size_of::<u32>()
    }

    fn with(self, facts: Arc<Facts>) -> Recognized {
        Recognized {
            functions: self.functions,
            eager: self.eager,
            facts,
        }
    }
}

/// The bytes of the outermost functions of `nodes` that are not `eager`.
fn later_bytes(nodes: &[Node], eager: impl Fn(&Node) -> bool) -> usize {
    let (mut i, mut bytes) = (0, 0);
    while let Some(n) = nodes.get(i) {
        if eager(n) {
            i += 1;
        } else {
            bytes += (n.end - n.start) as usize;
            i = n.next as usize;
        }
    }
    bytes
}

/// The facts of a text, or of a function, whose skipped bodies are all valid.
#[derive(Debug)]
pub(crate) struct Recognized {
    /// In the order of the text, which is the order in which the scope pass meets them.
    pub(crate) functions: PVec<FnFacts>,
    /// The functions that compile together with the code around them, in the order of the text:
    /// the `{` of an eager body, or the start of an arrow function.
    pub(crate) eager: Vec<u32>,
    pub(crate) facts: Arc<Facts>,
}

impl Recognized {
    /// Whether the function whose body starts at `at` (an arrow function: that starts at `at`)
    /// compiles together with the code around it.
    pub(crate) fn is_eager(&self, at: u32) -> bool {
        self.eager.binary_search(&at).is_ok()
    }

    /// The bytes of the functions, also arrow functions, that do not compile with the whole text.
    pub(crate) fn later_bytes(&self) -> usize {
        later_bytes(&self.facts.nodes, |n| self.is_eager(n.at))
    }

    /// The bytes that the compiles of all functions that wait for a call read more than once, if they
    /// all run: the text of each function that is no blank in the compile of the function around it.
    ///
    /// | | Counts |
    /// |---|---|
    /// | An arrow function | in full: it is no skipped body, so the function around it parses it too |
    /// | Another function | its key and its parameters in full; its body, which is blank there, costs its notes and the blanks in it: an eighth or less |
    /// | A class whose constructor waits | the text outside its bodies (fields, static blocks, keys): the constructor compiles with all of it ([`Goal::Class`]) |
    /// | Notes that are not kept (`kept.rs` N2, N4) | each compile reads all of its text for them once more |
    pub(crate) fn read_again(&self) -> usize {
        let facts = &self.facts;
        let kept = facts.whole && facts.size() <= kept::FILE_BYTES;
        let waits = |n: &&Node| n.cold == n.start;
        let function = |n: &Node| {
            let (all, head) = ((n.end - n.start) as usize, (n.at - n.start) as usize);
            let parsed = if n.arrow {
                all
            } else {
                head + (all - head) / 8
            };
            parsed + if kept { 0 } else { all }
        };
        let functions: usize = facts.nodes.iter().filter(waits).map(function).sum();
        let small = crate::one::small();
        let constructor = |c: &&ClassNode| {
            let n = c.constructor.map(|i| &facts.nodes[i as usize]);
            n.is_some_and(|n| !n.joined && waits(&n) && n.end - n.start > small)
        };
        let classes = facts.classes.iter().filter(constructor);
        functions + classes.map(|c| facts.outside_bodies(c)).sum::<usize>()
    }

    /// Empty lists with the memory of these.
    pub(crate) fn into_lists(mut self) -> Bodies {
        release_pool(&mut self.functions);
        self.eager.clear();
        Bodies {
            functions: self.functions,
            eager: self.eager,
        }
    }

    /// The free names of `f`, each one once. `text`: that of the facts.
    fn free<'t>(&'t self, text: &'t str, f: &FnFacts) -> impl Iterator<Item = &'t str> + use<'t> {
        self.facts.texts(text, f.free.clone())
    }
}

/// The facts for the scope pass over the AST of the skeleton: it takes them body by body, in the
/// order of the text.
pub(crate) struct Skipped<'t> {
    /// The text of the facts, not the skeleton.
    pub(crate) text: &'t str,
    facts: &'t Recognized,
    /// The fact after the last one that was taken.
    next: Cell<usize>,
    /// How many facts are not taken.
    left: Cell<usize>,
}

impl<'t> Skipped<'t> {
    pub(crate) fn new(text: &'t str, facts: &'t Recognized) -> Self {
        Self::part(text, facts, 0..u32::MAX)
    }

    /// How many skipped bodies remain untaken (initially the total in this range).
    pub(crate) fn count(&self) -> usize {
        self.left.get()
    }

    /// The bodies in the range `part`: the scope pass sees that part of the AST only.
    pub(crate) fn part(text: &'t str, facts: &'t Recognized, part: core::ops::Range<u32>) -> Self {
        let before = |at: u32| facts.functions.partition_point(|f| f.body_open < at);
        let first = before(part.start);
        Self {
            text,
            facts,
            next: Cell::new(first),
            left: Cell::new(before(part.end) - first),
        }
    }

    /// The facts of the body whose `{` is at `body_open`: the next one in the text, but for the
    /// fields of a class, which the scope pass visits before its methods. `None`: an eager body, or
    /// no body of the facts with its names, and then [`Skipped::all_taken`] is false from then on.
    pub(crate) fn take(&self, body_open: u32) -> Option<&'t FnFacts> {
        if self.facts.is_eager(body_open) {
            return None;
        }
        let functions = &self.facts.functions;
        let mut at = self.next.get();
        if functions.get(at).is_none_or(|f| f.body_open != body_open) {
            let found = functions.binary_search_by_key(&body_open, |f| f.body_open);
            at = found.unwrap_or(usize::MAX);
        }
        let f = functions.get(at).filter(|f| f.free.start != NO_LIST);
        self.next.set(at.saturating_add(1));
        self.left.set(match f {
            Some(_) => self.left.get().wrapping_sub(1),
            None => usize::MAX / 2,
        });
        f
    }

    /// The free names of `f`, each one once.
    pub(crate) fn free(&self, f: &FnFacts) -> impl Iterator<Item = &'t str> + use<'t> {
        self.facts.free(self.text, f)
    }

    /// Each body of the text was taken, and no other one was asked for.
    pub(crate) fn all_taken(&self) -> bool {
        self.left.get() == 0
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
    /// `if (a) function f() {}`, a label before a function, and the name of a catch parameter for a
    /// function in a block of the `catch`.
    SloppyBlockFunction,
    PrivateName,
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
    /// A template after `?.`, or `new a?.b`.
    OptionalChain,
    /// `??` beside `||` or `&&`.
    Nullish,
    /// The file is mostly data ([`Parser::mostly_data`]).
    Data,
    DeleteName,
    // Early errors, or what is near one.
    Target,
    DuplicateProto,
    CoverInit,
    Parameters,
    Redeclare,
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
    /// `await` is an operator.
    awaits: bool,
    /// `return` has a function.
    returns: bool,
    new_target: bool,
    super_property: bool,
    super_call: bool,
    in_loop: bool,
    in_switch: bool,
    /// [`Node::cold`] of the function.
    cold: u32,
    /// The functions here that have this [`Node::cold`] compile in the unit that the pass is for
    /// ([`scan`]), and the others are its stubs. [`LATER`]: they are no part of its code, so only a
    /// first call to come needs their names.
    root: u32,
    /// The start of the nearest function that is no arrow function, or 0: the code of the program, or
    /// of a field or a static block.
    owner: u32,
    /// The labels of this function start here in [`Parser::labels`].
    labels: u32,
    /// [`FnFacts::uses`] of the nearest function that is no arrow function.
    uses: u8,
    /// The place of the last `yield`, `await`, `super` or `new.target` of that function, or 0. In
    /// the key of a method or in the heritage of a class it belongs to the function around that,
    /// and it is an error, or a name, in the text of the method or the class alone.
    placed: u32,
    /// The open class bodies around the code.
    classes: u32,
    /// The code uses a private name, or a function in it does that stands in the same classes.
    private: bool,
}

struct Label {
    name: NameId,
    /// It labels a loop: `continue` may name it.
    looped: bool,
}

struct Parser<'s, const FILE: bool> {
    lx: Lexer<'s, FILE>,
    names: Names<'s>,
    arrows: ArrowScan,
    cx: Context,
    labels: Vec<Label>,
    /// The function literal that starts here is probably called at once.
    hint: u32,
    /// The last primary expression was such a literal.
    hinted: bool,
    private: class::PrivateNames,
    /// The last `new` expression had no `( .. )`.
    bare_new: bool,
    /// The open parameter list names one parameter twice.
    repeats: bool,
    /// Where [`Parser::mostly_data`] looks at the text again; `u32::MAX`: nowhere.
    data_at: u32,
    nest: u32,
    /// An upper bound of the AST height of what the open recursion step has parsed.
    height: u32,
    nodes: Vec<Node>,
    classes: Vec<ClassNode>,
    free: Vec<NameId>,
    /// With this many names in `free`, a function that no unit needs now gets no list.
    room: usize,
    /// As [`Facts::whole`].
    whole: bool,
    text: &'s str,
    literals: Literals,
    code: Code,
    exports: module::Exports,
    /// As in [`scan`]; `u32::MAX`: none.
    goal: u32,
    declaration: bool,
    /// The helper of the pass.
    ahead: Option<Ahead>,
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
pub(crate) fn recognize(text: &str, code: Code) -> Result<Recognized, NotSure> {
    whole_text::<false>(text, code, u32::MAX, 0, None)
}

/// [`recognize`] for the shared text of an eval, with a helper on the worker if the text is long
/// (`ahead.rs`). The facts are the same.
///
/// # Errors
///
/// As [`recognize`].
pub(crate) fn recognize_shared(text: &SourceText, code: Code) -> Result<Recognized, NotSure> {
    let facts = whole_text::<false>(text, code, u32::MAX, 0, Ahead::start(text));
    // If the pass alone refuses the text (A2 of `ahead.rs`), `check_skeleton_unit` still asks the full path.
    #[cfg(any(test, debug_assertions))]
    if let Ok(facts) = &facts
        && let Ok(alone) = recognize(text, code)
    {
        assert!(
            facts.facts.same(&alone.facts, text),
            "other facts with a helper"
        );
    }
    facts
}

/// The same for the text of a file: with [`Facts::units`]. In [`LazyMode::Auto`] the pass stops in a
/// text that is mostly data, and small functions compile with the top level (F7 of `one.rs`).
///
/// # Errors
///
/// As [`recognize`], and [`Reason::Data`].
pub(crate) fn recognize_file(
    text: &str,
    code: Code,
    mode: LazyMode,
) -> Result<Recognized, NotSure> {
    let (data_at, small) = match mode {
        LazyMode::Auto => (DATA_FIRST, crate::one::small()),
        LazyMode::Force => (u32::MAX, 0),
    };
    whole_text::<true>(text, code, data_at, small, None)
}

fn whole_text<const FILE: bool>(
    text: &str,
    code: Code,
    data_at: u32,
    small: u32,
    ahead: Option<Ahead>,
) -> Result<Recognized, NotSure> {
    let (literals, arrows) = (Literals::Unknown, ArrowScan::default());
    let limits = Limits {
        room: room::<FILE>(text),
        data_at,
    };
    let facts = scan_with::<FILE>(text, code, literals, None, false, limits, (arrows, ahead))?;
    Ok(facts.program(small))
}

/// The first look of [`Parser::mostly_data`]; the next ones are at 2, 4, 8 .. times this.
const DATA_FIRST: u32 = 1 << 20;

/// How far a pass goes.
#[derive(Clone, Copy)]
struct Limits {
    /// The most names for functions that this compile does not need; a list that starts within it is
    /// written in full.
    room: usize,
    /// [`Parser::data_at`].
    data_at: u32,
}

impl Limits {
    /// To the end of the text, with these [`Limits::room`] names.
    fn whole(room: usize) -> Self {
        let data_at = u32::MAX;
        Self { room, data_at }
    }
}

/// The most names that the pass over a text writes for the first calls to come: as many bytes as the
/// text and 16 KB, and no more than `kept.rs` can keep. No text of JetStream needs a fifth of that.
fn room<const FILE: bool>(text: &str) -> usize {
    let most = if FILE { kept::FILE_BYTES } else { kept::BYTES };
    (text.len() + (16 << 10)).min(most) / size_of::<NameId>()
}

/// The facts of `text` for the compile of one function of it alone, from [`Facts::one`]. `goal`:
/// the start of that function, or of the class of that constructor. Before it stands only the
/// wrapper of `one.rs`, which has no arrow function. `declaration`: the function is
/// an expression here and a declaration in another text, so its name is no name of its own.
/// `literals`: what is known of the regex literals.
///
/// # Errors
///
/// As [`recognize`].
pub(crate) fn scan(
    text: &str,
    code: Code,
    literals: Literals,
    goal: u32,
    declaration: bool,
) -> Result<Facts, NotSure> {
    // With a scan from the `(` of the wrapper on, a guess in it could be another one than in the
    // text that the function comes from.
    let arrows = ArrowScan::after(goal);
    let limits = Limits::whole(0);
    scan_with::<false>(
        text,
        code,
        literals,
        Some(goal),
        declaration,
        limits,
        (arrows, None),
    )
}

/// [`scan`], or with no `goal` the pass for the unit of the whole text.
fn scan_with<const FILE: bool>(
    text: &str,
    code: Code,
    literals: Literals,
    goal: Option<u32>,
    declaration: bool,
    limits: Limits,
    (arrows, ahead): (ArrowScan, Option<Ahead>),
) -> Result<Facts, NotSure> {
    if text.len() > (u32::MAX / 4) as usize {
        return Err(NotSure {
            why: Reason::Work,
            at: 0,
        });
    }
    // Code has a function in some 150 to 400 bytes.
    let functions = text.len() / 128 + 4;
    let mut p = Parser::<FILE>::new(text, text.len(), code, literals, functions, limits, arrows);
    if let Some(goal) = goal {
        p.goal = goal;
        // The goal sets its own.
        p.cx.root = LATER;
    }
    p.declaration = declaration;
    p.ahead = ahead;
    match p.program() {
        Ok(()) => {
            let mut names = p.names.ranges();
            if let Some(ahead) = &mut p.ahead {
                ahead.finish(&mut names, &mut p.free);
            }
            Ok(Facts {
                nodes: p.nodes,
                classes: p.classes,
                free: p.free,
                names,
                whole: p.whole,
                units: p.lx.units_bound(),
            })
        }
        Err(Stop) => {
            // The lexer's error came first.
            let (why, at) = p.lx.bad.or(p.why).unwrap_or((Reason::Syntax, p.lx.start));
            Err(NotSure { why, at })
        }
    }
}

impl<'s, const FILE: bool> Parser<'s, FILE> {
    /// The parser at the start of `text`, with room for `functions` functions. `hint`: length of
    /// the slice being scanned (for sizing the name hash table).
    fn new(
        text: &'s str,
        hint: usize,
        code: Code,
        literals: Literals,
        functions: usize,
        limits: Limits,
        arrows: ArrowScan,
    ) -> Self {
        Self {
            lx: Lexer::new(text),
            names: Names::new(text, hint),
            arrows,
            cx: Context {
                strict: false,
                generator: false,
                awaits: false,
                returns: false,
                new_target: false,
                super_property: false,
                super_call: false,
                in_loop: false,
                in_switch: false,
                cold: NO_COLD,
                root: NO_COLD,
                owner: 0,
                labels: 0,
                uses: 0,
                placed: 0,
                classes: 0,
                private: false,
            },
            private: class::PrivateNames::default(),
            labels: Vec::new(),
            hint: u32::MAX,
            hinted: false,
            bare_new: false,
            repeats: false,
            data_at: limits.data_at,
            nest: 0,
            height: 0,
            nodes: Vec::with_capacity(functions),
            classes: Vec::new(),
            free: Vec::with_capacity(functions * 4),
            room: limits.room,
            whole: true,
            text,
            literals,
            code,
            exports: module::Exports::default(),
            goal: u32::MAX,
            declaration: false,
            ahead: None,
            arena: None,
            regexes: 0,
            why: None,
        }
    }
}

impl<const FILE: bool> Parser<'_, FILE> {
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

    /// A `,` stands before the current token, in an array or an object with `units` before it (U3 of
    /// `units.rs`).
    #[inline(always)]
    fn element_starts(&mut self, units: u32) -> Gram {
        self.lx.element_starts(units);
        if FILE && self.lx.start >= self.data_at {
            return self.mostly_data();
        }
        Ok(())
    }

    /// Stops the pass in a large array or object if few functions that wait for a call stand before
    /// this place: the text is probably data, and L6 of `file.rs` would make the rest of the pass
    /// useless. That rule asks for twice as many: code can stand behind the data. In a function that
    /// waits, data is a part of what the load leaves out.
    #[cold]
    #[inline(never)]
    fn mostly_data(&mut self) -> Gram {
        let read = self.lx.start;
        self.data_at = read.saturating_mul(2);
        let at_once = |cold: u32| cold == NO_COLD;
        if !at_once(self.cx.cold) {
            return Ok(());
        }
        let later = later_bytes(&self.nodes, |n| at_once(n.cold) || n.joined);
        if later < read as usize / (2 * crate::file::LATER_PART) {
            return self.fail(Reason::Data);
        }
        Ok(())
    }

    /// [`Node::cold`] of a function that starts at `start`.
    #[inline]
    fn cold(&self, start: u32, hinted: bool) -> u32 {
        if hinted { self.cx.cold } else { start }
    }

    /// [`Context::root`] in the parameters and the body of a function with this [`Node::cold`].
    /// `goal`: the pass is for its compile.
    #[inline]
    fn root(&self, cold: u32, goal: bool) -> u32 {
        if goal { cold } else { self.cx.root }
    }

    /// A new node of the function that starts at `start`: its body, or the arrow function, starts
    /// at `at`. [`Parser::close_node`] sets the rest.
    fn open_node(&mut self, start: u32, at: u32, arrow: bool) -> u32 {
        debug_assert!(self.nodes.last().is_none_or(|n| n.at < at));
        let node = self.nodes.len() as u32;
        self.nodes.push(Node {
            start,
            end: at + 1,
            at,
            keep_to: if arrow { self.cx.owner } else { at + 1 },
            cold: self.cx.cold,
            next: node + 1,
            free: NO_LIST,
            body_free: NO_LIST,
            all_free: NO_LIST,
            uses: 0,
            arrow,
            placed: false,
            joined: false,
        });
        node
    }

    /// The function `f` ends at `end`; its node is `node`. `needed`: the unit that the pass is for
    /// needs its free names.
    fn close_node(&mut self, node: u32, f: names::Function, end: u32, needed: bool) -> Gram {
        let from = self.free.len();
        let listed = needed || from < self.room;
        self.whole &= listed;
        let arrow = self.nodes[node as usize].arrow;
        let closed = if listed {
            self.names.close_function::<true>(f, arrow, &mut self.free)
        } else {
            self.names.close_function::<false>(f, arrow, &mut self.free)
        };
        let closed = self.named(closed)?;
        if closed.arguments {
            self.cx.uses |= ARGUMENTS;
        }
        let next = self.nodes.len() as u32;
        // C2 of `class.rs`. The function stands in as many classes as the code around it.
        let joined = self.cx.private && self.cx.classes > 0;
        let n = &mut self.nodes[node as usize];
        n.joined = joined;
        n.end = end;
        n.next = next;
        n.uses = self.cx.uses;
        if listed {
            n.free = from as u32;
            n.body_free = closed.body_free;
            n.all_free = self.free.len() as u32;
        }
        Ok(())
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
