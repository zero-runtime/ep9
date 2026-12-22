//! (A1 EVAL-LAZY, stage 2) Compiles one function of a lazy unit at its first call, from the text
//! of that function alone (`ep9_bytecode::FunctionRequest`, rules Q1 to Q5 there).
//!
//! ```text
//! unit with a stub of g            caller's thread: the text of g in a wrapper, the names and
//!   source .. g(a) { .. } ..       modes of the scopes around g (Work)
//!       |                                         |
//!       v                                         v
//! (function g(a) { .. })  --recognize_one--> NotSure ------------------------------> None
//!                                 |
//!                                 v
//!     the skeleton: the bodies of the functions in g are blank (recognize/skeleton.rs)
//!                                 |
//!                                 v
//!     oxc, oxc_semantic --> scope::outer::analyze_one --> lazy_unit::generate_one
//!                           (g in the scopes of the unit)  (g, and stubs of its functions)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | F1 | Only a wrapper and the own text of the function are read, so the work is linear in that text. Of the scopes around it only the slots whose name is a word of the text take part ([`Words`]); each other slot costs at most a hash of its name. The VM counts the scopes, the slots and the names, and takes the whole text when they are many | A first call must not cost more for a larger text around it. A script of a library has some 100 names around a function of 100 bytes |
//! | F2 | The wrapper gives the text the grammar of its place: strict mode, `super`, `new.target`. Nothing else of the place changes how a valid function parses | `await` and `yield` as names are refused |
//! | F3 | The AST has offsets of the small text. Only the positions and ranges that go into the unit move, by `base` (`UnitCtx::base`) | No walk to move the spans |
//! | F4 | It runs on the thread of the caller when that has the room (`l1::run_small_jobs_here`) | Two switches of the thread cost as much as a short function |
//! | F5 | Anything that is not certain gives no answer ([`Refused`]) | Q3 |
//!
//! The wrappers:
//!
//! | Function | Text |
//! |---|---|
//! | `function` | `(` f `)`; a declaration then has no scope for its name (`Outer::declared`) |
//! | method, accessor | `({` m `})` |
//! | class constructor, its range is the class | `(` c `)`; the class can have no constructor |
//! | arrow function | `(` a `)`, and around it a function, a method or a derived constructor, as in the unit |

use std::borrow::Cow;
use std::cell::Cell;

use ep9_bytecode::{
    CodeKind, EvalContext, FragmentUnit, FunctionId, FunctionKind, FunctionMeta, FunctionRequest,
    ScopeFlags, ScopeKind, UnitBuilder, UnitString, VariableMode, is_stub,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Class, ClassElement, Expression, Function, MethodDefinitionKind, ObjectPropertyKind, Program,
    Statement,
};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

use crate::bytecodegen::lazy_unit::{NOTE_NAMED, NOTE_NOT_ALONE, OneJob, generate_one, read_notes};
use crate::bytecodegen::regopt::Scratch;
use crate::bytecodegen::{Job, Parsed};
use crate::l1::LimitScope;
use crate::recognize::{self, Reason, Skipped, skeleton};
use crate::regex_check::{self, Literals};
use crate::scope::outer::{One, Outer, OuterScope, analyze_one};
use crate::scope::{self, FunctionKind as Kind};
use crate::{FrontEnd, SourceOpts, Strictness};

/// The most scopes and slots around the function: each compile copies them.
const MAX_AROUND: usize = 1 << 16;

thread_local! {
    /// The arena of the last compile on this thread, empty: the next one needs no new memory.
    static ARENA: Cell<Option<Allocator>> = const { Cell::new(None) };
}
/// The largest arena that a thread keeps.
const ARENA_KEPT: usize = 1 << 20;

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
    let (work, context) = Work::new(request)?;
    let keep = work.text.len() <= SCRATCH_KEPT;
    let unit = if let Some(_limit) = LimitScope::small_here() {
        work.run()
    } else {
        let job = move || {
            let _limit = LimitScope::small();
            work.run()
        };
        crate::l1::run(crate::l1::WORKER, job).map_err(|_| Refused::Thread)?
    };
    let (unit, scratch) = unit?.ok_or(Refused::Meta)?;
    if keep {
        SCRATCH.set(Some(scratch));
    }
    Ok(FragmentUnit { unit, context })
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
    scopes: Vec<Place>,
    slots: Vec<Slot>,
    names: String,
    /// The slots with a TDZ that their mode does not show: scope and slot.
    tdz: Vec<(usize, u32)>,
}

/// A scope of a [`Chain`].
struct Place {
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

/// The words of a text: each run of the bytes of an ASCII name, also in a string or a comment. A
/// set of their hashes, so an answer "yes" can be wrong. The recognizer takes no text whose names
/// have other bytes or escapes.
struct Words {
    set: [u64; 64],
    /// The bytes of the longest word.
    longest: usize,
}

impl Words {
    fn of(text: &[u8]) -> Self {
        let mut words = Self {
            set: [0; 64],
            longest: 0,
        };
        let (mut h, mut len) = (0, 0);
        for &b in text {
            if is_word_byte(b) {
                h = Self::step(h, b);
                len += 1;
            } else if h != 0 {
                words.add(h, len);
                (h, len) = (0, 0);
            }
        }
        // The text of a function ends with a `}`, but an arrow function can end with a name.
        words.add(h, len);
        words
    }

    fn add(&mut self, h: u64, len: usize) {
        let (word, bit) = Self::place(h);
        self.set[word] |= bit;
        self.longest = self.longest.max(len);
    }

    /// Never 0 for a word byte: the byte is not 0, and the factor is odd.
    #[inline(always)]
    fn step(h: u64, b: u8) -> u64 {
        (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1
    }

    #[inline(always)]
    fn place(h: u64) -> (usize, u64) {
        ((h >> 58) as usize, 1 << ((h >> 52) & 63))
    }

    /// Whether the code of the text can use a slot of this name: a word of the text, or a name
    /// that no source text spells (`this`, `.home_object`, `#x`). A name that is longer than every
    /// word is not read: the names around a function can be longer than all of its text.
    fn can_use(&self, name: &[u8]) -> bool {
        match name {
            [] => return false,
            b"this" | b"new.target" => return true,
            [b, ..] if !is_word_byte(*b) => return b.is_ascii(),
            _ if name.len() > self.longest => return false,
            _ => {}
        }
        let mut h = 0;
        for &b in name {
            if !is_word_byte(b) {
                return b.is_ascii();
            }
            h = Self::step(h, b);
        }
        let (word, bit) = Self::place(h);
        self.set[word] & bit != 0
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// One compile: all that the worker needs.
struct Work {
    /// The wrapper with the text of the function, and where the text starts.
    text: String,
    start: u32,
    /// Where `text` starts in the source of the unit (wrapping).
    base: u32,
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
}

/// The fragment unit, and the buffers for the next one. `None`: [`Refused::Meta`].
type Made = Option<(ep9_bytecode::VerifiedUnit, Box<Scratch>)>;

impl Work {
    fn new(request: &FunctionRequest<'_>) -> Result<(Work, EvalContext), Refused> {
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
        let source = unit.source.as_deref().ok_or(Refused::Unit)?;
        let range = f.source_start as usize..f.source_end as usize;
        let source = source.get(range).ok_or(Refused::Unit)?;

        let mut scratch = SCRATCH.take().unwrap_or_default();
        let mut builder = UnitBuilder::fragment_of(unit, scratch.take_builder());
        let mut chain = Chain::default();
        let words = Words::of(source.as_bytes());
        chain.fill(
            unit,
            f.outer_scope.ok_or(Refused::Unit)?,
            &words,
            &mut builder,
        )?;
        let flags = chain.read_notes(unit, f)?;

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
        let strict = chain
            .scopes
            .last()
            .is_some_and(|s| s.flags.contains(ScopeFlags::STRICT));
        let (before, after) = form.wrapper();
        let directive = if strict { USE_STRICT } else { "" };
        let text = [directive, before, source, after].concat();
        let start = (directive.len() + before.len()) as u32;
        let work = Work {
            text,
            start,
            base: f.source_start.wrapping_sub(start),
            form,
            chain,
            declared: flags & NOTE_NAMED == 0,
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
        };
        Ok((work, context))
    }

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
        let text = self.text.as_str();
        // The text around the function was checked before its unit had stubs.
        let facts = recognize::recognize_one(text, self.start + 1, Literals::Checked)
            .map_err(|refused| Refused::Text(refused.why))?;
        // The recognizer bounds the height of the AST (R6), far below the caps of the full path.
        if !crate::l1::passes_fit(recognize::MAX_HEIGHT) {
            return Err(Refused::Parse);
        }
        let blank = if facts.functions.is_empty() {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(skeleton::build(text, &facts))
        };
        let parsed =
            regex_check::parse_with(allocator, &blank, SourceType::script(), Literals::Checked)
                .map_err(|_| Refused::Parse)?;
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return Err(Refused::Parse);
        }
        let program = &parsed.program;
        debug_assert!(crate::check_depth_of(program, &blank).is_ok());
        let built = SemanticBuilder::new_compiler().build(program);
        if built.diagnostics.has_errors() {
            return Err(Refused::Parse);
        }

        let (one, part) = find(program, self.form).ok_or(Refused::Parse)?;
        let opts = SourceOpts::script(Strictness::Sloppy);
        let skipped = Skipped::part(text, &facts, part);
        let outer = self
            .chain
            .outer(self.strict, self.declared)
            .ok_or(Refused::Unit)?;
        let analysis = {
            let fe = FrontEnd {
                source: &blank,
                opts,
                program,
                semantic: &built.semantic,
            };
            analyze_one(&fe, &outer, one, &skipped)
                .map_err(|_| Refused::Parse)?
                .ok_or(Refused::Scopes)?
        };
        if !skipped.all_taken() {
            return Err(Refused::Scopes);
        }
        drop(built);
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
            source: text,
            opts,
            program,
        };
        generate_one(parsed, &analysis, job).map_err(|_| Refused::Code)
    }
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
    /// that `builder` makes. The slots are those that a function with `words` can use.
    fn fill(
        &mut self,
        unit: &ep9_bytecode::CompiledUnit,
        inner: ep9_bytecode::ScopeId,
        words: &Words,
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
                // Another name is no word of a text that the recognizer takes.
                let UnitString::Latin1(name) = unit.string(slot.name) else {
                    return None;
                };
                if !words.can_use(name) {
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
            self.scopes.push(Place {
                kind: s.kind,
                flags: s.flags,
                end: self.slots.len(),
            });
        }
        Ok(())
    }

    /// The flags in the notes of the stub `f`; its slots go to `tdz`.
    fn read_notes(
        &mut self,
        unit: &ep9_bytecode::CompiledUnit,
        f: &ep9_bytecode::Function,
    ) -> Result<u32, Refused> {
        let mut slots = Vec::new();
        let flags = read_notes(&f.constants, |scope, slot| slots.push((scope, slot)));
        if flags & NOTE_NOT_ALONE != 0 {
            return Err(Refused::NotAlone);
        }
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
            None => Ok(flags),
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
