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
//! | F1 | Only a wrapper and the own text of the function are read, so the work is linear in that text. Of the scopes around it only the slots with a name that the function uses take part ([`Used`]); each other slot costs at most a hash of its name. The VM counts the scopes, the slots and the names, and takes the whole text when they are many | A first call must not cost more for a larger text around it. A script of a library has some 100 names around a function of 100 bytes |
//! | F2 | The wrapper gives the text the grammar of its place: strict mode, `super`, `new.target`. Nothing else of the place changes how a valid function parses | `await` and `yield` as names are refused |
//! | F3 | The AST has offsets of the small text. Only the positions and ranges that go into the unit move, by `base` (`UnitCtx::base`) | No walk to move the spans |
//! | F4 | It runs on the thread of the caller when that has the room (`l1::run_small_jobs_here`) | Two switches of the thread cost as much as a short function |
//! | F5 | Anything that is not certain gives no answer ([`Refused`]) | Q3 |
//! | F6 | `oxc_semantic` does not run: the scope pass gives the nodes their ids (`scope/collect.rs`). Its errors are early errors, and the eval of the text reported each one: on the full path it ran, and the recognizer takes only what the full path takes (`recognize` R1, R2). Debug builds run it, find no error and compare the unit | It would count and link the same names a second time |
//!
//! The wrappers:
//!
//! | Function | Text |
//! |---|---|
//! | `function` | `(` f `)`; a declaration then has no scope for its name (`Outer::declared`) |
//! | method, accessor | `({` m `})` |
//! | class constructor, its range is the class | `(` c `)`; the class can have no constructor |
//! | arrow function | `(` a `)`, and around it a function, a method or a derived constructor, as in the unit |

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use ep9_bytecode::intern::HashKeys;
use ep9_bytecode::{
    CodeKind, EvalContext, FragmentUnit, FunctionId, FunctionKind, FunctionMeta, FunctionRequest,
    ScopeFlags, ScopeKind, UnitBuilder, UnitString, VariableMode, is_stub,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Class, ClassElement, Expression, Function, MethodDefinitionKind, ObjectPropertyKind, Program,
    Statement,
};
use oxc_span::SourceType;

use crate::bytecodegen::lazy_unit::{NOTE_NAMED, NOTE_NOT_ALONE, OneJob, generate_one, read_notes};
use crate::bytecodegen::regopt::Scratch;
use crate::bytecodegen::{Job, Parsed};
use crate::l1::LimitScope;
use crate::recognize::{self, Facts, Goal, OneFacts, Reason, Skipped, kept, skeleton};
use crate::regex_check::{self, Literals};
use crate::scope::outer::{One, Outer, OuterScope, analyze_one};
use crate::scope::{self, FunctionKind as Kind};
use crate::{SourceOpts, Strictness};

/// The most scopes and slots around the function: each compile copies them.
const MAX_AROUND: usize = 1 << 16;

thread_local! {
    /// The arena of the last compile on this thread, empty: the next one needs no new memory.
    static ARENA: Cell<Option<Allocator>> = const { Cell::new(None) };
}
/// The largest arena that a thread keeps.
const ARENA_KEPT: usize = 1 << 20;

thread_local! {
    /// The buffers of the scope pass, of the last compile on this thread.
    static ANALYSIS: Cell<Option<scope::ScopeAnalysis>> = const { Cell::new(None) };
}
/// The most scopes, bindings and references of an analysis whose buffers a thread keeps.
const ANALYSIS_KEPT: usize = 1 << 12;

thread_local! {
    /// The buffers of the generator, of the last request from this thread.
    static SCRATCH: Cell<Option<Box<Scratch>>> = const { Cell::new(None) };
}
/// The buffers are linear in the text: a thread keeps those of a text of this many bytes or less.
const SCRATCH_KEPT: usize = 1 << 14;

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Refused {
    /// The unit is of direct eval code or no eval code, has no source, or the function is no stub.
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
    compile_one_or_why(request).ok()
}

/// [`compile_one`], with the reason of a `None`.
pub(crate) fn compile_one_or_why(request: &FunctionRequest<'_>) -> Result<FragmentUnit, Refused> {
    let place = Place::of(request)?;
    let work = place.work(request, place.kept_facts(request))?;
    let one = place.compile(work);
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

/// The scopes around the function, the root first, with the slots that it can use: a copy, for
/// the worker thread.
#[derive(Default)]
struct Chain {
    scopes: Vec<ChainScope>,
    slots: Vec<Slot>,
    names: String,
    /// The slots with a TDZ that their mode does not show: scope and slot.
    tdz: Vec<(usize, u32)>,
}

/// A scope of a [`Chain`].
struct ChainScope {
    kind: ScopeKind,
    flags: ScopeFlags,
    /// Its part of [`Chain::slots`] ends here.
    end: usize,
}

/// A slot of a [`Chain`].
struct Slot {
    index: u32,
    mode: VariableMode,
    /// The end of its name in [`Chain::names`].
    end: usize,
}

/// The names that a function uses from around it. They are ASCII: the recognizer takes no text with
/// another name.
struct Used<'t> {
    names: HashSet<&'t [u8], HashKeys>,
    /// [`Used::bit`] of each name: most slots around a function have a name with none of them.
    bits: u128,
}

impl<'t> Used<'t> {
    fn of(names: impl Iterator<Item = &'t str>) -> Self {
        let mut used = Self {
            names: HashSet::default(),
            bits: 0,
        };
        used.names.extend(names.map(str::as_bytes));
        for name in &used.names {
            used.bits |= Self::bit(name);
        }
        used
    }

    /// Of the length and the first byte.
    fn bit(name: &[u8]) -> u128 {
        1 << ((name.len() ^ usize::from(name[0]) << 2) & 127)
    }

    /// Whether the code of the function can use a slot of this name: a name that it uses, or one
    /// that no source text spells (`this`, `.home_object`, `#x`).
    fn has(&self, name: &[u8]) -> bool {
        match name {
            [] => false,
            b"this" | b"new.target" => true,
            [b, ..] if !is_word_byte(*b) => b.is_ascii(),
            _ => self.bits & Self::bit(name) != 0 && self.names.contains(name),
        }
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// What a request says of its function, before any look at its text.
struct Place<'r> {
    f: &'r ep9_bytecode::Function,
    source: &'r Arc<str>,
    outer: ep9_bytecode::ScopeId,
    form: Form,
    /// No function expression with a name: the wrapper makes such an expression of a declaration,
    /// but then the function does not bind its name.
    declared: bool,
    /// The code around the function is strict.
    strict: bool,
    /// Where the text of the function starts in the wrapped text.
    start: u32,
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
    Source(Arc<str>),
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
        if index == 0
            || !is_stub(f)
            || request.context.direct
            || unit.header.code_kind != CodeKind::Eval
        {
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
        let notes = read_notes(&f.constants, |_, _| ());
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
            start: 0,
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

    /// The facts that the eval of the text left.
    fn kept_facts(&self, request: &FunctionRequest<'_>) -> Option<Found> {
        let facts = kept::find(request.unit)?;
        Some(Found {
            facts: facts.one(self.goal(self.f.source_start), self.base())?,
            text: Text::Source(Arc::clone(self.source)),
        })
    }

    /// The facts from the text of the function.
    fn scan(&self) -> Result<Found, Refused> {
        let (before, after) = self.form.wrapper();
        let text = [self.directive(), before, self.text(), after].concat();
        let (goal, declaration) = (self.start, self.declared);
        // The text around the function was checked before its unit had stubs.
        let job = move || {
            let facts = recognize::scan(&text, Literals::Checked, goal, declaration);
            (facts, text)
        };
        let (facts, text) = run(job)?;
        let facts = facts.map_err(|refused| Refused::Text(refused.why))?;
        let facts = Arc::<Facts>::new(facts).one(self.goal(self.start), 0);
        Ok(Found {
            facts: facts.ok_or(Refused::Parse)?,
            text: Text::Wrapped(text),
        })
    }

    /// The fragment unit.
    fn compile(&self, work: Work) -> Result<FragmentUnit, Refused> {
        let keep = work.blank.len() <= SCRATCH_KEPT;
        let (unit, scratch) = run(move || work.run())??.ok_or(Refused::Meta)?;
        if keep {
            SCRATCH.set(Some(scratch));
        }
        Ok(FragmentUnit {
            unit,
            context: self.context.clone(),
        })
    }

    /// The work with the facts `kept` or, without them, those of a scan.
    fn work(&self, request: &FunctionRequest<'_>, kept: Option<Found>) -> Result<Work, Refused> {
        let found = match kept {
            Some(found) => found,
            None => self.scan()?,
        };
        let (unit, f) = (request.unit, self.f);
        let mut scratch = SCRATCH.take().unwrap_or_default();
        let mut builder = UnitBuilder::fragment_of(unit, scratch.take_builder());
        let mut chain = Chain::default();
        let used = Used::of(found.facts.free(found.text.as_str()));
        chain.fill(unit, self.outer, &used, &mut builder)?;
        chain.read_notes(unit, f)?;
        drop(used);
        let (before, after) = self.form.wrapper();
        let blank = skeleton::wrapped(
            [self.directive(), before],
            self.text(),
            &found.facts.inside,
            after,
        );
        Ok(Work {
            blank,
            base: self.base(),
            form: self.form,
            chain,
            declared: self.declared,
            strict: unit.header.strict,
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
            found,
            #[cfg(any(test, debug_assertions))]
            semantic: false,
        })
    }

    /// Debug builds: the unit is the one of the function with no kept facts (`recognize/kept.rs`
    /// N3), and `oxc_semantic` has no error (F6).
    #[cfg(any(test, debug_assertions))]
    fn check(&self, request: &FunctionRequest<'_>, one: Option<&FragmentUnit>) {
        let Some(one) = one else { return };
        let other = self.work(request, None).and_then(|mut work| {
            work.semantic = true;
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
            Err(why) => panic!("{why:?} without kept facts: {}", self.text()),
        }
    }
}

/// One compile: all that the worker needs.
struct Work {
    /// The wrapped text of the function, with blanks for the bodies of the functions in it.
    blank: String,
    /// Where `blank` starts in the source of the unit (wrapping).
    base: u32,
    found: Found,
    form: Form,
    chain: Chain,
    declared: bool,
    /// The unit's code is strict.
    strict: bool,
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
type Made = Option<(ep9_bytecode::VerifiedUnit, Box<Scratch>)>;

impl Work {
    /// With a stack limit ([`LimitScope::small`]).
    fn run(self) -> Result<Made, Refused> {
        let mut arena = ARENA.take().unwrap_or_default();
        let unit = self.run_in(&arena);
        if arena.capacity() <= ARENA_KEPT {
            arena.reset();
            ARENA.set(Some(arena));
        }
        unit
    }

    fn run_in(self, allocator: &Allocator) -> Result<Made, Refused> {
        let blank = self.blank.as_str();
        let facts = &self.found.facts.inside;
        // The recognizer bounds the height of the AST (R6), far below the caps of the full path.
        if !crate::l1::passes_fit(recognize::MAX_HEIGHT) {
            return Err(Refused::Parse);
        }
        let parsed =
            regex_check::parse_with(allocator, blank, SourceType::script(), Literals::Checked)
                .map_err(|_| Refused::Parse)?;
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return Err(Refused::Parse);
        }
        let program = &parsed.program;
        debug_assert!(crate::check_depth_of(program, blank).is_ok());

        let (one, part) = find(program, self.form).ok_or(Refused::Parse)?;
        let skipped = Skipped::part(self.found.text.as_str(), facts, part);
        let outer = self
            .chain
            .outer(self.strict, self.declared)
            .ok_or(Refused::Unit)?;
        #[cfg(any(test, debug_assertions))]
        let built = self.semantic.then(|| semantic(program));
        #[cfg(any(test, debug_assertions))]
        let ids = built.as_ref().map(|b| b.scoping());
        #[cfg(not(any(test, debug_assertions)))]
        let ids = None;
        let buffers = ANALYSIS.take().unwrap_or_default();
        let analysis = analyze_one(ids, &outer, one, &skipped, buffers).ok_or(Refused::Scopes)?;
        if !skipped.all_taken() {
            return Err(Refused::Scopes);
        }
        let id = scope::FunctionId(1);
        let name = None;
        let job = OneJob {
            unit: self.builder,
            around: self.chain.scopes.len(),
            stub: self.stub,
            strict: self.strict,
            job: match one {
                One::Function(node, _) => Job::Function { node, id, name },
                One::Arrow(node) => Job::Arrow { node, id, name },
                One::DefaultConstructor(class, _) => Job::DefaultConstructor { class, id, name },
            },
            base: self.base,
            eager: &facts.eager,
            scratch: self.scratch,
        };
        let parsed = Parsed {
            source: blank,
            opts: SourceOpts::script(Strictness::Sloppy),
            program,
        };
        let made = generate_one(parsed, &analysis, job).map_err(|_| Refused::Code);
        let size = analysis.scopes().len() + analysis.bindings().len();
        if size + analysis.references().len() <= ANALYSIS_KEPT {
            ANALYSIS.set(Some(analysis.cleared()));
        }
        made
    }
}

/// F6: no error, and its ids on the nodes.
#[cfg(any(test, debug_assertions))]
fn semantic<'a>(program: &'a Program<'a>) -> oxc_semantic::Semantic<'a> {
    let built = oxc_semantic::SemanticBuilder::new_compiler().build(program);
    let errors = &built.diagnostics;
    assert!(!errors.has_errors(), "the recognizer took {errors:?}");
    built.semantic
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

impl Chain {
    /// The scope `inner` of `unit` and all scopes around it, also as the first scopes of the unit
    /// that `builder` makes. The slots are those that a function with the names `used` can use.
    fn fill(
        &mut self,
        unit: &ep9_bytecode::CompiledUnit,
        inner: ep9_bytecode::ScopeId,
        used: &Used<'_>,
        builder: &mut UnitBuilder,
    ) -> Result<(), Refused> {
        let mut ids = Vec::new();
        let mut at = Some(inner);
        while let Some(s) = at {
            ids.push(s);
            // The verifier: a scope around another one has a smaller id.
            at = unit.scopes.get(s.index()).ok_or(Refused::Unit)?.outer;
        }
        let mut all = 0;
        let mut outer = None;
        for s in ids.iter().rev() {
            let s = &unit.scopes[s.index()];
            all += 1 + s.slots.len();
            if all > MAX_AROUND {
                return Err(Refused::Around);
            }
            outer = Some(builder.add_scope_around(s, outer, |i| {
                let slot = &s.slots[i];
                // Another name is no name of a text that the recognizer takes.
                let UnitString::Latin1(name) = unit.string(slot.name) else {
                    return None;
                };
                if !used.has(name) {
                    return None;
                }
                let name = std::str::from_utf8(name).ok()?;
                self.names.push_str(name);
                self.slots.push(Slot {
                    index: i as u32,
                    mode: slot.mode,
                    end: self.names.len(),
                });
                Some(name)
            }));
            self.scopes.push(ChainScope {
                kind: s.kind,
                flags: s.flags,
                end: self.slots.len(),
            });
        }
        Ok(())
    }

    /// The slots in the notes of the stub `f` go to `tdz`.
    fn read_notes(
        &mut self,
        unit: &ep9_bytecode::CompiledUnit,
        f: &ep9_bytecode::Function,
    ) -> Result<(), Refused> {
        let mut slots = Vec::new();
        read_notes(&f.constants, |scope, slot| slots.push((scope, slot)));
        // The notes have the ids of the unit, from the inner scopes to the outer ones.
        let mut slots = slots.into_iter().peekable();
        let (mut at, mut i) = (f.outer_scope, self.scopes.len());
        while let Some(s) = at {
            i = i.checked_sub(1).ok_or(Refused::Unit)?;
            while let Some((_, slot)) = slots.next_if(|&(scope, _)| scope == s.0) {
                self.tdz.push((i, slot));
            }
            at = unit.scopes[s.index()].outer;
        }
        match slots.next() {
            Some(_) => Err(Refused::Unit),
            None => Ok(()),
        }
    }

    fn outer(&self, strict: bool, declared: bool) -> Option<Outer<'_>> {
        let (mut done, mut from) = (0, 0);
        let mut scopes = Vec::with_capacity(self.scopes.len());
        for scope in &self.scopes {
            let slots = self.slots[done..scope.end].iter().map(|slot| {
                let name = &self.names[from..slot.end];
                from = slot.end;
                (slot.index, name, slot.mode)
            });
            scopes.push(OuterScope::new(scope.kind, scope.flags, slots)?);
            done = scope.end;
        }
        let this = scopes.iter().rposition(OuterScope::has_this);
        let mut this_has_tdz = false;
        for &(scope, slot) in &self.tdz {
            let is_this = scopes.get_mut(scope)?.set_tdz(slot);
            this_has_tdz |= is_this && this == Some(scope);
        }
        Some(Outer {
            scopes,
            strict,
            declared,
            this_has_tdz,
        })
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
            let derived = class.heritage.is_some();
            match (constructor(class), derived) {
                (Some(f), true) => function(f, Kind::DerivedConstructor),
                (Some(f), false) => function(f, Kind::ClassConstructor),
                (None, _) => {
                    let kind = if derived {
                        Kind::DefaultDerivedConstructor
                    } else {
                        Kind::DefaultConstructor
                    };
                    // No body of the class is seen.
                    let end = class.span.end;
                    Some((One::DefaultConstructor(class, kind), end..end))
                }
            }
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
