//! (A1 EVAL-LAZY, stage 2) Compiles one function of a lazy unit at its first call, from the text
//! of that function alone (`ep9_bytecode::FunctionRequest`, rules Q1 to Q5 there).
//!
//! ```text
//! unit with a stub of g                  the notes on the functions in g, its free names:
//!   source .. g(a) { .. } ..               kept from the eval (recognize/kept.rs), else
//!       |                                  recognize::scan of g in a wrapper --> NotSure: None
//!       v                                                       |
//! (function g(a) { .. })   the skeleton: the bodies of the functions in g are blank
//!       |                  (recognize/skeleton.rs), and the modes of the scopes around g (Work)
//!       v
//!     oxc --> scope::outer::analyze_one ---> lazy_unit::generate_one
//!             (g in the scopes of the unit)  (g, and stubs of its functions)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | F1 | Only a wrapper and the own text of the function are read, so the work is linear in that text. Of the scopes around it only the slots with a name that the function uses take part ([`Used`]); each other slot costs at most a hash of its name. In eval code the VM counts the scopes, the slots and the names, and takes the whole text when they are many. In a file nothing counts them: a scope with many slots has a table of their names there (`ep9_bytecode::SlotNames`), and each name that the function uses costs a search in it | A first call must not cost more for a larger text around it. A script of a library has some 100 names around a function of 100 bytes |
//! | F2 | The wrapper gives the text the grammar of its place: strict mode, `super`, `new.target`. Nothing else of the place changes how a valid function parses | `await` and `yield` as names are refused |
//! | F3 | The AST has offsets of the small text. Only the positions and ranges that go into the unit move, by `base` (`UnitCtx::base`) | No walk to move the spans |
//! | F4 | It runs on the thread of the caller when that has the room (`l1::run_small_jobs_here`) | Two switches of the thread cost as much as a short function |
//! | F5 | Anything that is not certain gives no answer ([`Refused`]) | Q3 |
//! | F6 | `oxc_semantic` does not run: the scope pass gives the nodes their ids (`scope/collect.rs`). Its errors are early errors, and the eval of the text reported each one: on the full path it ran, and the recognizer takes only what the full path takes (`recognize` R1, R2). Debug builds run it, find no error and compare the unit | It would count and link the same names a second time |
//! | F7 | In a file, a function of up to [`SMALL`] bytes in the function compiles with it, and so on inwards. In [`LazyMode::Auto`](crate::bytecodegen::LazyMode) also one that stands in the code of the file itself | A small function costs its parse, a unit and the copy of the scopes around it when it compiles alone, more than its code. Most of them are callbacks, which run as soon as the function does. For an eval text the bound of the VM on the functions is enough |
//!
//! The wrappers:
//!
//! | Function | Text |
//! |---|---|
//! | `function` | `(` f `)`; a declaration then has no scope for its name (`Outer::declared`) |
//! | method, accessor | `({` m `})` |
//! | class constructor, its range is the class | `(` c `)` |
//! | arrow function | `(` a `)`, and around it a function, a method or a derived constructor, as in the unit |

use std::cell::Cell;
use std::sync::Arc;

use ep9_bytecode::{
    CodeKind, EvalContext, FragmentUnit, FunctionId, FunctionKind, FunctionMeta, FunctionRequest,
    LocalExportEntry, ModuleRecords, ScopeFlags, SourceText, UnitBuilder, UnitString, is_stub,
    is_word_byte,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Class, ClassElement, Expression, Function, MethodDefinitionKind, ObjectPropertyKind, Program,
    Statement,
};
use oxc_span::SourceType;

use crate::buffers;
use crate::bytecodegen::lazy_unit::{
    NOTE_NAMED, NOTE_NOT_ALONE, Note, OneJob, generate_one, read_notes,
};
use crate::bytecodegen::regopt::Scratch;
use crate::bytecodegen::{Job, Parsed};
use crate::l1::LimitScope;
use crate::recognize::{
    self, Bodies, Code, Facts, Goal, OneFacts, Reason, Skipped, kept, skeleton,
};
use crate::regex_check::{self, Literals};
use crate::scope::NameId;
use crate::scope::names::{NameIndex, Names};
use crate::scope::outer::{One, Outer, analyze_one};
use crate::scope::{self, FunctionKind as Kind};
use crate::{SourceOpts, Strictness};

/// F7.
pub(crate) const SMALL: u32 = 128;

#[cfg(not(test))]
pub(crate) const fn small() -> u32 {
    SMALL
}

#[cfg(test)]
thread_local! {
    /// [`SMALL`] of this thread, or `EP9_SMALL`.
    pub(crate) static SMALL_NOW: std::cell::Cell<u32> = {
        let n = std::env::var("EP9_SMALL").ok().and_then(|v| v.parse().ok());
        std::cell::Cell::new(n.unwrap_or(SMALL))
    };
}

#[cfg(test)]
pub(crate) fn small() -> u32 {
    SMALL_NOW.get()
}

/// The most scopes around the function, and slots in eval code: each compile copies them.
const MAX_AROUND: usize = 1 << 16;

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Refused {
    /// The unit is of direct eval code, has no source, or the function is no stub
    /// that a closure can have: the function around it is a stub too, so nothing makes one, and
    /// the stub has no name and no notes (`bytecodegen/lazy_unit.rs`, L3).
    Unit,
    /// The stub says so ([`NOTE_NOT_ALONE`]).
    NotAlone,
    /// A field initializer.
    Initializer,
    /// More than [`MAX_AROUND`].
    Around,
    /// The recognizer does not take the text.
    Text(Reason),
    /// oxc found an error, or the thread has too little stack.
    Parse,
    /// The function uses a binding of its place that has no slot (`scope/outer.rs`, O2).
    Scopes,
    /// The function is not the one of the stub.
    Meta,
    /// The generator has an error or a limit.
    Code,
    /// No worker thread.
    Thread,
}

/// Compiles the function of `request` alone. `None`: the caller compiles the whole text.
#[must_use]
pub fn compile_one(request: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    if request.function.0 == 0 {
        return crate::file::whole(request.unit).map(|unit| FragmentUnit {
            unit,
            context: request.context.clone(),
        });
    }
    compile_one_or_why(request).ok()
}

/// [`compile_one`], with the reason of a `None`.
pub(crate) fn compile_one_or_why(request: &FunctionRequest<'_>) -> Result<FragmentUnit, Refused> {
    let place = Place::of(request)?;
    let work = place.work(request, true)?;
    let one = place.compile(work);
    buffers::make_room(place.text().len(), true);
    #[cfg(any(test, debug_assertions))]
    place.check(request, one.as_ref().ok());
    one
}

/// Runs a small job here if the thread has the room, else on the worker.
fn run<R: Send + 'static>(job: impl FnOnce() -> R + Send + 'static) -> Result<R, Refused> {
    if let Some(_limit) = LimitScope::small_here() {
        return Ok(job());
    }
    let job = move || {
        let _limit = LimitScope::small();
        job()
    };
    crate::l1::run(crate::l1::WORKER, job).map_err(|_| Refused::Thread)
}

/// What an arrow function has from the function around it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    Program,
    Function,
    Method,
    DerivedConstructor,
}

/// The wrapper of the text (module doc).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Function,
    Method,
    Class,
    Arrow(Around),
}

impl Form {
    fn wrapper(self) -> (&'static str, &'static str) {
        match self {
            Form::Function | Form::Class | Form::Arrow(Around::Program) => ("(", ")"),
            Form::Method => ("({", "})"),
            Form::Arrow(Around::Function) => ("(function(){(", ")})"),
            Form::Arrow(Around::Method) => ("({m(){(", ")}})"),
            Form::Arrow(Around::DerivedConstructor) => ("(class extends x{constructor(){(", ")}})"),
        }
    }
}

const USE_STRICT: &str = "\"use strict\";";

/// The buffers of a compile that the unit does not need. A thread keeps them for its next one, up to
/// [`KEPT_BYTES`].
#[derive(Default)]
struct Buffers {
    outer: Outer,
    used: Used,
    /// The scopes around the function, the innermost first.
    around: Vec<ep9_bytecode::ScopeId>,
    /// Empty: for [`Facts::one`].
    lists: Bodies,
}

const KEPT_BYTES: usize = 64 << 10;

thread_local! {
    static KEPT: Cell<Option<Box<Buffers>>> = const { Cell::new(None) };
}

impl Buffers {
    /// Those that the thread kept, or new ones: empty.
    fn kept() -> Box<Self> {
        KEPT.take().unwrap_or_default()
    }

    fn keep(mut self: Box<Self>) {
        if self.bytes() <= KEPT_BYTES {
            self.outer.clear();
            self.used.clear();
            self.around.clear();
            KEPT.set(Some(self));
        }
    }

    fn bytes(&self) -> usize {
        self.outer.buffer_bytes()
            + self.used.names.buffer_bytes()
            + self.used.index.buffer_bytes()
            + self.around.capacity() * size_of::<ep9_bytecode::ScopeId>()
            + self.lists.buffer_bytes()
    }
}

/// The names that a function uses from around it. They are ASCII: the recognizer takes no text with
/// another name.
#[derive(Default)]
struct Used {
    names: Names,
    index: NameIndex,
    /// [`Used::bit`] of each name: most slots around a function have a name with none of them.
    bits: u128,
}

impl Used {
    fn add(&mut self, name: &str) {
        self.bits |= Self::bit(name.as_bytes());
        self.index.find_or_add(&mut self.names, name);
    }

    fn clear(&mut self) {
        self.names.clear();
        self.index.clear();
        self.bits = 0;
    }

    /// Every name for which [`Used::has`] can be true, but for those that are no word.
    fn all(&self) -> impl Iterator<Item = &[u8]> {
        let names = (0..self.names.len()).map(|i| self.names.get(NameId(i as u32)).as_bytes());
        names.chain(Self::ALWAYS)
    }

    /// The names of words that no source text spells for a binding.
    const ALWAYS: [&'static [u8]; 2] = [b"this", b"new.target"];

    const ALWAYS_BITS: u128 = Self::bit(Self::ALWAYS[0]) | Self::bit(Self::ALWAYS[1]);

    /// Of the length and the first byte.
    #[inline(always)]
    const fn bit(name: &[u8]) -> u128 {
        1 << ((name.len() ^ (name[0] as usize) << 2) & 127)
    }

    /// Whether the code of the function can use a slot of this name: a name that it uses, or one
    /// that no source text spells (`this`, `.home_object`, `#x`).
    #[inline(always)]
    fn has(&self, name: &[u8]) -> bool {
        match name {
            [] => false,
            [b, ..] if !is_word_byte(*b) => b.is_ascii(),
            _ if (self.bits | Self::ALWAYS_BITS) & Self::bit(name) == 0 => false,
            _ => Self::ALWAYS.contains(&name) || self.index.find(&self.names, name).is_some(),
        }
    }
}

/// What a request says of its function, before any look at its text.
struct Place<'r> {
    f: &'r ep9_bytecode::Function,
    source: &'r SourceText,
    outer: ep9_bytecode::ScopeId,
    form: Form,
    /// No function expression with a name: the wrapper makes such an expression of a declaration,
    /// but then the function does not bind its name.
    declared: bool,
    /// The code around the function is strict.
    strict: bool,
    /// The kind of the unit.
    code: CodeKind,
    /// Where the text of the function starts in the wrapped text.
    start: u32,
    /// F7: the most bytes of a function in this one that compiles with it.
    small: u32,
    /// The context of the fragment.
    context: EvalContext,
}

/// The facts of the function, and the text of their names.
struct Found {
    facts: OneFacts,
    text: Text,
}

enum Text {
    /// The facts are of the eval text.
    Source(SourceText),
    /// The facts are of the wrapped text of the function.
    Wrapped(String),
}

impl Text {
    fn as_str(&self) -> &str {
        match self {
            Self::Source(text) => text,
            Self::Wrapped(text) => text,
        }
    }
}

impl<'r> Place<'r> {
    fn of(request: &FunctionRequest<'r>) -> Result<Self, Refused> {
        let unit = request.unit;
        let index = request.function.index();
        let f = unit.functions.get(index).ok_or(Refused::Unit)?;
        if index == 0 || !is_stub(f) || request.context.direct {
            return Err(Refused::Unit);
        }
        let parent = f.parent.and_then(|p| unit.functions.get(p.index()));
        if parent.is_none_or(is_stub) {
            return Err(Refused::Unit);
        }
        let source = unit.source.as_ref().ok_or(Refused::Unit)?;
        if source
            .get(f.source_start as usize..f.source_end as usize)
            .is_none()
        {
            return Err(Refused::Unit);
        }
        let (around, context) = around(request);
        let form = match f.kind {
            FunctionKind::Normal => Form::Function,
            FunctionKind::Method | FunctionKind::Getter | FunctionKind::Setter => Form::Method,
            FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor => Form::Class,
            FunctionKind::Arrow => Form::Arrow(around),
            FunctionKind::ClassFieldsInitializer => return Err(Refused::Initializer),
            FunctionKind::Script | FunctionKind::Module | FunctionKind::Eval => {
                return Err(Refused::Unit);
            }
        };
        let notes = read_notes(&f.constants, |_| ());
        if notes & NOTE_NOT_ALONE != 0 {
            return Err(Refused::NotAlone);
        }
        let outer = f.outer_scope.ok_or(Refused::Unit)?;
        let strict = unit.scopes.get(outer.index()).ok_or(Refused::Unit)?.flags;
        let strict = strict.contains(ScopeFlags::STRICT);
        let mut place = Self {
            f,
            source,
            outer,
            form,
            declared: notes & NOTE_NAMED == 0,
            strict,
            code: unit.header.code_kind,
            start: 0,
            small: match unit.header.code_kind {
                CodeKind::Eval => 0,
                CodeKind::Script | CodeKind::Module => small(),
            },
            context,
        };
        place.start = (place.directive().len() + form.wrapper().0.len()) as u32;
        Ok(place)
    }

    fn directive(&self) -> &'static str {
        if self.strict { USE_STRICT } else { "" }
    }

    /// The text of the function alone.
    fn text(&self) -> &'r str {
        &self.source[self.f.source_start as usize..self.f.source_end as usize]
    }

    /// Where the wrapped text starts in the source of the unit (wrapping).
    fn base(&self) -> u32 {
        self.f.source_start.wrapping_sub(self.start)
    }

    /// The function as [`Facts::one`] asks for it, in a text that has its first byte at `start`.
    fn goal(&self, start: u32) -> Goal {
        let end = start + (self.f.source_end - self.f.source_start);
        match self.form {
            Form::Class => Goal::Class(start, end),
            Form::Function | Form::Method | Form::Arrow(_) => Goal::Function(start, end),
        }
    }

    /// The facts that the eval of the text left. `lists`: empty.
    fn kept_facts(&self, request: &FunctionRequest<'_>, lists: Bodies) -> Option<Found> {
        let facts = kept::find(request.unit)?;
        let goal = self.goal(self.f.source_start);
        Some(Found {
            facts: facts.one(goal, self.base(), self.small, lists)?,
            text: Text::Source(self.source.clone()),
        })
    }

    /// The facts from the text of the function.
    fn scan(&self) -> Result<Found, Refused> {
        let (before, after) = self.form.wrapper();
        let text = [self.directive(), before, self.text(), after].concat();
        let code = match self.code {
            CodeKind::Module => Code::InModule,
            CodeKind::Script | CodeKind::Eval => Code::Script,
        };
        let (goal, declaration) = (self.start, self.declared);
        // The text around the function was checked before its unit had stubs.
        let job = move || {
            let facts = recognize::scan(&text, code, Literals::Checked, goal, declaration);
            (facts, text)
        };
        let (facts, text) = run(job)?;
        let facts = facts.map_err(|refused| Refused::Text(refused.why))?;
        let facts = Arc::<Facts>::new(facts);
        let facts = facts.one(self.goal(self.start), 0, self.small, Bodies::default());
        Ok(Found {
            facts: facts.ok_or(Refused::Parse)?,
            text: Text::Wrapped(text),
        })
    }

    /// The fragment unit.
    fn compile(&self, work: Work) -> Result<FragmentUnit, Refused> {
        let (unit, scratch, buffers) = run(move || work.run())??.ok_or(Refused::Meta)?;
        scratch.keep();
        buffers.keep();
        Ok(FragmentUnit {
            unit,
            context: self.context.clone(),
        })
    }

    /// The work with the facts of the eval, if `kept` and there are some, or those of a scan.
    fn work(&self, request: &FunctionRequest<'_>, kept: bool) -> Result<Work, Refused> {
        let mut buffers = Buffers::kept();
        let found = if kept {
            self.kept_facts(request, std::mem::take(&mut buffers.lists))
        } else {
            None
        };
        let found = match found {
            Some(found) => found,
            None => self.scan()?,
        };
        let (unit, f) = (request.unit, self.f);
        let mut scratch = Scratch::kept();
        let mut builder = UnitBuilder::fragment_of(unit, scratch.take_builder());
        for name in found.facts.free(found.text.as_str()) {
            buffers.used.add(name);
        }
        buffers.fill(request, self.outer, &mut builder)?;
        read_tdz(&mut buffers.outer, unit, f)?;
        buffers.outer.strict = unit.header.strict;
        buffers.outer.declared = self.declared;
        Ok(Work {
            source: self.source.clone(),
            directive: self.directive(),
            form: self.form,
            found,
            buffers,
            job: UnitJob {
                base: self.base(),
                code: unit.header.code_kind,
                stub: FunctionMeta {
                    kind: f.kind,
                    flags: f.flags,
                    name: f.name.map(|n| unit.string(n).clone()),
                    parent: Some(FunctionId(0)),
                    outer_scope: None,
                    source_start: f.source_start,
                    source_end: f.source_end,
                    parameter_count: f.parameter_count,
                    length: f.length,
                },
                builder,
                scratch,
                #[cfg(any(test, debug_assertions))]
                semantic: false,
            },
        })
    }

    /// Debug builds: the unit is the one of the function with no kept facts (`recognize/kept.rs`
    /// N3), and `oxc_semantic` has no error (F6).
    #[cfg(any(test, debug_assertions))]
    fn check(&self, request: &FunctionRequest<'_>, one: Option<&FragmentUnit>) {
        let Some(one) = one else { return };
        let other = self.work(request, false).and_then(|mut work| {
            work.job.semantic = true;
            self.compile(work)
        });
        match other {
            Ok(other) => assert!(
                *one == other,
                "another unit with kept facts: {}",
                self.text()
            ),
            // The wrapper is some levels of nesting more than the place in the text.
            Err(Refused::Text(Reason::Depth | Reason::Stack | Reason::Work)) => {}
            // The facts are those of a pass with a helper, and the pass alone refuses the text too (A2 of
            // `recognize/ahead.rs`).
            Err(Refused::Text(_)) if self.code == CodeKind::Eval && self.is_refused_alone() => {}
            Err(why) => panic!("{why:?} without kept facts: {}", self.text()),
        }
    }

    /// Debug builds: the recognizer does not take the whole text without a helper.
    #[cfg(any(test, debug_assertions))]
    fn is_refused_alone(&self) -> bool {
        let text = self.source.clone();
        run(move || recognize::recognize(&text, Code::Script).is_err()).is_ok_and(|refused| refused)
    }
}

/// One compile: all that the worker needs.
struct Work {
    /// The source of the unit.
    source: SourceText,
    directive: &'static str,
    form: Form,
    found: Found,
    buffers: Box<Buffers>,
    job: UnitJob,
}

/// The part of a [`Work`] that goes into the unit.
struct UnitJob {
    /// Where the wrapped text starts in the source of the unit (wrapping).
    base: u32,
    /// The kind of the unit.
    code: CodeKind,
    /// The metadata of the stub.
    stub: FunctionMeta,
    /// Of the unit with the stub ([`UnitBuilder::fragment_of`]).
    builder: UnitBuilder,
    scratch: Box<Scratch>,
    /// The ids of the nodes come from `oxc_semantic`, as in the compile of a whole text.
    #[cfg(any(test, debug_assertions))]
    semantic: bool,
}

/// The fragment unit, and the buffers for the next one. `None`: [`Refused::Meta`].
type Made = Option<(ep9_bytecode::VerifiedUnit, Box<Scratch>, Box<Buffers>)>;

impl Work {
    /// With a stack limit ([`LimitScope::small`]).
    fn run(self) -> Result<Made, Refused> {
        let (found, mut buffers, job) = (self.found, self.buffers, self.job);
        let (before, after) = self.form.wrapper();
        let text = &self.source[job.stub.source_start as usize..job.stub.source_end as usize];
        let inside = &found.facts.inside;
        // The wrapped text of the function, with blanks for the bodies of the functions in it.
        let before = [self.directive, before];
        let made = skeleton::with_wrapped(before, text, inside, after, |blank| {
            buffers::with(blank.len(), |arena, kept| {
                job.run(self.form, blank, &found, &buffers.outer, arena, kept)
            })
        })?;
        buffers.lists = found.facts.inside.into_lists();
        Ok(made.map(|(unit, scratch)| (unit, scratch, buffers)))
    }
}

impl UnitJob {
    fn run(
        self,
        form: Form,
        blank: &str,
        found: &Found,
        outer: &Outer,
        allocator: &Allocator,
        kept: &mut scope::ScopeAnalysis,
    ) -> Result<Option<(ep9_bytecode::VerifiedUnit, Box<Scratch>)>, Refused> {
        let facts = &found.facts.inside;
        // The recognizer bounds the height of the AST (R6), far below the caps of the full path.
        if !crate::l1::passes_fit(recognize::MAX_HEIGHT) {
            return Err(Refused::Parse);
        }
        // The function of a module can have `import.meta`.
        let (opts, source_type) = match self.code {
            CodeKind::Module => (SourceOpts::module(), SourceType::mjs()),
            CodeKind::Script | CodeKind::Eval => {
                (SourceOpts::script(Strictness::Sloppy), SourceType::script())
            }
        };
        let parsed = regex_check::parse_with(allocator, blank, source_type, Literals::Checked)
            .map_err(|_| Refused::Parse)?;
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return Err(Refused::Parse);
        }
        let program = &parsed.program;
        debug_assert!(crate::check_depth_of(program, blank).is_ok());

        let (one, part) = find(program, form).ok_or(Refused::Parse)?;
        let skipped = Skipped::part(found.text.as_str(), facts, part);
        #[cfg(any(test, debug_assertions))]
        let built = self.semantic.then(|| semantic(blank, program));
        #[cfg(any(test, debug_assertions))]
        let ids = built.as_ref().map(|b| b.scoping());
        #[cfg(not(any(test, debug_assertions)))]
        let ids = None;
        let buffers = std::mem::take(kept);
        let analysis = analyze_one(ids, outer, one, &skipped, buffers).ok_or(Refused::Scopes)?;
        if !skipped.all_taken() {
            return Err(Refused::Scopes);
        }
        let id = scope::FunctionId(1);
        let name = None;
        let job = OneJob {
            unit: self.builder,
            around: outer.len(),
            stub: self.stub,
            code: self.code,
            strict: outer.strict,
            job: match one {
                One::Function(node, _) => Job::Function { node, id, name },
                One::Arrow(node) => Job::Arrow { node, id, name },
            },
            base: self.base,
            eager: &facts.eager,
            cells: &outer.cells(),
            scratch: self.scratch,
        };
        let parsed = Parsed {
            source: blank,
            shared: None,
            opts,
            program,
        };
        let made = generate_one(parsed, &analysis, job).map_err(|_| Refused::Code);
        *kept = analysis;
        made
    }
}

/// F6: no error, and its ids on the nodes.
#[cfg(any(test, debug_assertions))]
fn semantic<'a>(source: &str, program: &'a Program<'a>) -> oxc_semantic::Semantic<'a> {
    crate::semantic(source, program).unwrap_or_else(|e| panic!("the recognizer took {e}: {source}"))
}

/// The function around the stub that an arrow function has its `this` from, and the context for
/// the requests into the fragment of the stub: what holds at its place.
fn around(request: &FunctionRequest<'_>) -> (Around, EvalContext) {
    let functions = &request.unit.functions;
    let mut at = functions[request.function.index()].parent;
    while let Some(p) = at
        && p.0 != 0
        && functions[p.index()].kind == FunctionKind::Arrow
    {
        at = functions[p.index()].parent;
    }
    let of_unit = request.context;
    let around = match at {
        Some(p) if p.0 != 0 => match functions[p.index()].kind {
            FunctionKind::DerivedConstructor => Around::DerivedConstructor,
            FunctionKind::Normal => Around::Function,
            _ => Around::Method,
        },
        _ if of_unit.super_call_ok => Around::DerivedConstructor,
        _ if of_unit.super_property_ok => Around::Method,
        _ if of_unit.new_target_ok => Around::Function,
        _ => Around::Program,
    };
    let method = matches!(around, Around::Method | Around::DerivedConstructor);
    let context = EvalContext {
        strict: of_unit.strict,
        in_function: around != Around::Program,
        in_method: method,
        in_derived_ctor: around == Around::DerivedConstructor,
        new_target_ok: around != Around::Program,
        super_property_ok: method,
        super_call_ok: around == Around::DerivedConstructor,
        ..EvalContext::default()
    };
    (around, context)
}

impl Buffers {
    /// The scope `inner` of the unit and all scopes around it, to `outer` and also as the first
    /// scopes of the unit that `builder` makes. The slots are those that a function with the names
    /// `used` can use.
    fn fill(
        &mut self,
        request: &FunctionRequest<'_>,
        inner: ep9_bytecode::ScopeId,
        builder: &mut UnitBuilder,
    ) -> Result<(), Refused> {
        let unit = request.unit;
        let mut at = Some(inner);
        while let Some(s) = at {
            self.around.push(s);
            // The verifier: a scope around another one has a smaller id.
            at = unit.scopes.get(s.index()).ok_or(Refused::Unit)?.outer;
        }
        builder.reserve(self.around.len(), 0);
        let eval = unit.header.code_kind == CodeKind::Eval;
        let mut all = 0;
        let (used, around) = (&self.used, &mut self.outer);
        let mut outer = None;
        for &id in self.around.iter().rev() {
            let s = &unit.scopes[id.index()];
            all += 1 + if eval { s.slots.len() } else { 0 };
            if all > MAX_AROUND {
                return Err(Refused::Around);
            }
            let places = unit.places_of(id);
            let mut slot = |i: usize| {
                let slot = &s.slots[i];
                // Another name is no name of a text that the recognizer takes.
                let UnitString::Latin1(name) = unit.string(slot.name) else {
                    return None;
                };
                if !used.has(name) {
                    return None;
                }
                let name = std::str::from_utf8(name).ok()?;
                let place = places.map_or(i as u32, |places| places[i]);
                around.add_slot(place, name, slot.mode);
                Some((place, name, slot.mode))
            };
            outer = Some(if eval {
                builder.add_scope_around(s, outer, |i| slot(i).map(|(_, name, _)| name))
            } else if let Some(found) = request.names.slots_of(unit, id, used.all()) {
                let slots = found.into_iter().filter_map(|i| slot(i as usize));
                builder.add_part_of_scope(s, outer, slots)
            } else {
                let slots = (0..s.slots.len()).filter_map(slot);
                builder.add_part_of_scope(s, outer, slots)
            });
            around.add_scope(s.kind, s.flags);
        }
        if let Some(records) = &unit.module_records {
            builder.set_module_records(used_cells(request, records, used, around));
        }
        Ok(())
    }
}

/// The names of the module that the function can use, to `around` with their cells. The result has
/// them too, for the requests into the fragment; nothing links the records of a fragment.
fn used_cells(
    request: &FunctionRequest<'_>,
    records: &ModuleRecords,
    used: &Used,
    around: &mut Outer,
) -> ModuleRecords<UnitString> {
    let unit = request.unit;
    let mut cells = Vec::new();
    request
        .names
        .cells_of(unit, records, used.all(), |id, cell| {
            if let UnitString::Latin1(bytes) = unit.string(id)
            // `*default*` is no name of a source text.
            && bytes.first() != Some(&b'*')
            && used.has(bytes)
            && std::str::from_utf8(bytes).is_ok()
            {
                cells.push((cell, id));
            }
        });
    // A name that is exported twice has one cell.
    cells.sort_unstable_by_key(|c| c.0);
    cells.dedup_by_key(|c| c.0);
    let mut out = ModuleRecords::default();
    for (cell, id) in cells {
        let name = unit.string(id);
        if let UnitString::Latin1(bytes) = name
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            around.add_cell(cell, text);
        }
        out.local_export_entries.push(LocalExportEntry {
            export_name: name.clone(),
            local_name: name.clone(),
            cell,
        });
    }
    out
}

/// The slots in the notes of the stub `f` get a TDZ, or lose it, in `outer`, which has all scopes
/// around `f`.
fn read_tdz(
    outer: &mut Outer,
    unit: &ep9_bytecode::CompiledUnit,
    f: &ep9_bytecode::Function,
) -> Result<(), Refused> {
    let mut slots = Vec::new();
    let mut cells = true;
    read_notes(&f.constants, |note| match note {
        Note::Slot {
            scope,
            slot,
            checked,
        } => slots.push((scope, slot, checked)),
        Note::Cell {
            cell,
            constant,
            checked,
        } => cells &= outer.set_cell(cell, constant, checked).is_some(),
    });
    if !cells {
        return Err(Refused::Unit);
    }
    // The notes have the ids of the unit, from the inner scopes to the outer ones.
    let mut slots = slots.into_iter().peekable();
    let (mut at, mut i) = (f.outer_scope, outer.len());
    while let Some(s) = at
        && slots.peek().is_some()
    {
        i = i.checked_sub(1).ok_or(Refused::Unit)?;
        while let Some((_, slot, tdz)) = slots.next_if(|&(scope, ..)| scope == s.0) {
            outer.set_tdz(i, slot, tdz);
        }
        at = unit.scopes[s.index()].outer;
    }
    match slots.next() {
        Some(_) => Err(Refused::Unit),
        None => Ok(()),
    }
}

/// The function in the AST of its wrapper, and the range of the text that the scope pass sees.
fn find<'a>(program: &'a Program<'a>, form: Form) -> Option<(One<'a>, core::ops::Range<u32>)> {
    let value = first_expression(&program.body)?;
    let function =
        |f: &'a Function<'a>, kind| Some((One::Function(f, kind), f.span.start..f.span.end));
    match form {
        Form::Function => match value {
            Expression::FunctionExpression(f) => function(f, Kind::Normal),
            _ => None,
        },
        Form::Method => {
            let m = first_method(value)?;
            let kind = match m.kind {
                oxc_ast::ast::ObjectMethodKind::Method => Kind::Method,
                oxc_ast::ast::ObjectMethodKind::Get => Kind::Getter,
                oxc_ast::ast::ObjectMethodKind::Set => Kind::Setter,
            };
            function(&m.value, kind)
        }
        Form::Class => {
            let Expression::ClassExpression(class) = value else {
                return None;
            };
            let kind = match class.heritage {
                Some(_) => Kind::DerivedConstructor,
                None => Kind::ClassConstructor,
            };
            function(constructor(class)?, kind)
        }
        Form::Arrow(around) => {
            let around = match around {
                Around::Program => None,
                Around::Function => match value {
                    Expression::FunctionExpression(f) => Some(&**f),
                    _ => return None,
                },
                Around::Method => Some(&*first_method(value)?.value),
                Around::DerivedConstructor => match value {
                    Expression::ClassExpression(class) => Some(constructor(class)?),
                    _ => return None,
                },
            };
            let value = match around {
                Some(f) => first_expression(&f.body.as_ref()?.statements)?,
                None => value,
            };
            match value {
                Expression::ArrowFunctionExpression(f) => {
                    Some((One::Arrow(f), f.span.start..f.span.end))
                }
                _ => None,
            }
        }
    }
}

fn first_expression<'a>(body: &'a [Statement<'a>]) -> Option<&'a Expression<'a>> {
    match body {
        [Statement::ExpressionStatement(s)] => Some(s.expression.without_parentheses()),
        _ => None,
    }
}

fn first_method<'a>(
    value: &'a Expression<'a>,
) -> Option<&'a oxc_ast::ast::ObjectMethodProperty<'a>> {
    match value {
        Expression::ObjectExpression(o) => match o.properties.as_slice() {
            [ObjectPropertyKind::MethodProperty(m)] => Some(m),
            _ => None,
        },
        _ => None,
    }
}

fn constructor<'a>(class: &'a Class<'a>) -> Option<&'a Function<'a>> {
    class.body.body.iter().find_map(|e| match e {
        ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor => {
            Some(&*m.value)
        }
        _ => None,
    })
}

#[cfg(test)]
pub(crate) mod tests;
