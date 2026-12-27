//! What the source text says at an instruction that throws a TypeError ([`SiteText`]): the front
//! end's part of `x.y is not a function`. The rules are those of V8's messages, measured with node
//! 24 for each form (its output is in the e2e programs `errors/type_error_*.js` of ep9_cli).
//!
//! ```text
//! unit, function, offset
//!   position table ──> source offset; opcode ──> what failed ([`What`]);
//!   the instructions before it with the same two ──> `nth` (`f()()`: both calls start at `f`)
//!   the bytes around the place: `f(`, `a.b.f(`, `new F(` ([`plain`]) ──> SiteText, with no parse
//!   else the text of the function, else the whole text ──> [`find`]: layer 0 here, oxc and
//!   [`Finder`] on the front-end worker of this thread, which waits ──> SiteText
//! ```
//!
//! A program can catch such errors at many places of a large file, so one answer must cost little: a
//! text over [`MAX_TEXT`] is not parsed. Any doubt gives no answer: the message then shows the value.

mod place;
mod plain;
#[cfg(test)]
mod tests;

pub use place::trace_place;

use core::fmt::Write as _;

use ep9_bytecode::{
    CodeKind, CompiledUnit, FunctionId, FunctionKind, Instructions, Opcode, PositionEntry, SiteText,
};
use oxc_ast::ast::{
    Argument, ArrayAssignmentTarget, ArrayExpression, ArrayExpressionElement, ArrayPattern,
    AssignmentExpression, AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
    BinaryOperator, BindingPattern, CallExpression, CatchParameter, Expression, ForOfStatement,
    ForStatementLeft, FormalParameter, NewExpression, ObjectAssignmentTarget, ObjectPattern,
    Program, PropertyKey, SimpleAssignmentTarget, TaggedTemplateExpression, UnaryOperator,
    VariableDeclarator, YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};

use crate::depth::PRESCAN_CAP;
use crate::{Goal, Lang, SourceOpts, Strictness};

/// The longest text that is parsed for one message, in bytes: 0.1 to 0.25 ms, with layer 0 and the two
/// switches of the thread.
const MAX_TEXT: usize = 1 << 13;

/// The longest text that goes into a message, in bytes: the VM keeps the answers.
const MAX_SHOWN: usize = 1 << 16;

/// Text of V8 for an expression that it does not print.
const VALUE: &str = "(intermediate value)";

/// What failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum What {
    Call,
    Construct,
    Iterate,
    Coerce,
}

impl What {
    fn of(op: Opcode) -> Option<What> {
        Some(match op {
            Opcode::CallAnyReceiver
            | Opcode::CallProperty
            | Opcode::CallProperty0
            | Opcode::CallProperty1
            | Opcode::CallProperty2
            | Opcode::CallUndefinedReceiver
            | Opcode::CallUndefinedReceiver0
            | Opcode::CallUndefinedReceiver1
            | Opcode::CallUndefinedReceiver2
            | Opcode::CallWithSpread => What::Call,
            Opcode::Construct | Opcode::ConstructWithSpread => What::Construct,
            Opcode::GetIterator | Opcode::CreateArrayFromIterable => What::Iterate,
            Opcode::ToObject => What::Coerce,
            _ => return None,
        })
    }
}

/// The instruction that failed.
struct Failed {
    what: What,
    /// The source offset of its position.
    at: u32,
    /// The instructions before it, in the same expression, with the same two.
    nth: usize,
    /// A call with one argument (the setter of a private accessor).
    one_argument: bool,
}

impl Failed {
    /// The instruction of `f` that holds the bytecode offset `offset`. It reads only what is around the
    /// place: `f` can be a megabyte of code.
    fn of(f: &ep9_bytecode::Function, offset: u32) -> Option<Failed> {
        let entries: &[PositionEntry] = &f.positions;
        let last = entries.partition_point(|e| e.bytecode_offset <= offset);
        let at = entries.get(last.checked_sub(1)?)?.source_offset;
        let instructions = |i: usize| {
            let start = entries.get(i).map_or(0, |e| e.bytecode_offset) as usize;
            let end = entries.get(i + 1).map(|e| e.bytecode_offset as usize);
            let code = f.bytecode.get(start..end.unwrap_or(f.bytecode.len()));
            Instructions::new(code.unwrap_or_default())
        };
        let offset = offset - entries.get(last - 1)?.bytecode_offset;
        let here = || instructions(last - 1).map_while(Result::ok);
        let failed = here().find(|i| offset < i.next_offset())?.opcode;
        let what = What::of(failed)?;
        let same = |w: &Option<What>| *w == Some(what);
        // The code between two calls that start at one place (`f(x)(y)`) is inside the outer one, so
        // it has no smaller source offset.
        let before = (0..last - 1)
            .rev()
            .take_while(|&i| entries[i].source_offset >= at)
            .filter(|&i| entries[i].source_offset == at)
            .flat_map(instructions)
            .filter(|i| i.as_ref().is_ok_and(|i| same(&What::of(i.opcode))));
        Some(Failed {
            what,
            at,
            nth: before.count()
                + here()
                    .take_while(|i| i.next_offset() <= offset)
                    .filter(|i| same(&What::of(i.opcode)))
                    .count(),
            one_argument: failed == Opcode::CallProperty1,
        })
    }
}

/// The hook of `ep9_vm` ([`ep9_bytecode::SiteTextHook`]).
pub fn site_text(unit: &CompiledUnit, function: FunctionId, offset: u32) -> Option<SiteText> {
    let text = unit.source.as_deref()?;
    let f = unit.functions.get(function.index())?;
    let failed = Failed::of(f, offset)?;
    // Only the call of a private accessor has the position of a `#name`.
    if failed.what == What::Call
        && let Some(name) = text
            .get(failed.at as usize..)
            .filter(|t| t.starts_with('#'))
    {
        let end = name[1..].find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
        return Some(SiteText::PrivateAccessor {
            name: name[..end.map_or(name.len(), |e| e + 1)].to_owned(),
            set: failed.one_argument,
        });
    }
    if failed.nth == 0
        && let Some(callee) = plain::callee(text, failed.what, failed.at as usize)
    {
        let answer = Some(SiteText::Operand(callee.to_owned()));
        #[cfg(debug_assertions)]
        if let Some(parsed) = parsed_text(unit, text, f, function, &failed, MAX_TEXT_CHECKED) {
            debug_assert_eq!(Some(parsed), answer, "the two ways to an answer");
        }
        return answer;
    }
    parsed_text(unit, text, f, function, &failed, MAX_TEXT)
}

/// The longest text whose answer from the bytes is compared with the one of the syntax tree.
#[cfg(debug_assertions)]
const MAX_TEXT_CHECKED: usize = if cfg!(test) { 1 << 16 } else { MAX_TEXT };

/// The answer from the syntax tree of the function, or of the whole text if the function does not parse
/// alone. The texts that are parsed for one answer have at most `most` bytes together.
fn parsed_text(
    unit: &CompiledUnit,
    text: &str,
    f: &ep9_bytecode::Function,
    function: FunctionId,
    failed: &Failed,
    most: usize,
) -> Option<SiteText> {
    let (what, nth) = (failed.what, failed.nth);
    let look = move |p: &Program<'_>, at| find_in(p, what, at, nth);
    parsed(unit, text, f, function, failed.at, most, look)?.0
}

/// What `look` finds at the source offset `at` in the syntax tree of the function, or of the whole text if
/// the function does not parse alone; then the bytes that stand before the function in what was parsed, and
/// the offset of the function (0 and 0 for the whole text).
fn parsed<T: Send + 'static>(
    unit: &CompiledUnit,
    text: &str,
    f: &ep9_bytecode::Function,
    function: FunctionId,
    at: u32,
    most: usize,
    look: impl Fn(&Program<'_>, u32) -> Option<T> + Clone + Send + 'static,
) -> Option<(T, u32, u32)> {
    let opts = match unit.header.code_kind {
        CodeKind::Module => SourceOpts::module(),
        _ => SourceOpts::script(Strictness::Sloppy),
    };
    // The text of a TypeScript unit has no types, but it can have an enum or a namespace.
    let opts = match unit.header.typescript {
        Some(_) => opts.with_lang(Lang::Ts),
        None => opts,
    };
    let (start, end) = (f.source_start as usize, f.source_end as usize);
    let mut room = most;
    if function.0 != 0
        && end - start <= room
        && let Some(own) = text.get(start..end)
        && (start..end).contains(&(at as usize))
    {
        room -= own.len();
        // What the function needs around it to parse alone.
        let (open, close) = match f.kind {
            FunctionKind::Method | FunctionKind::Getter | FunctionKind::Setter => {
                match has_private_name(own) {
                    true => ("(class{", "})"),
                    false => ("({", "})"),
                }
            }
            // (it can have the `new.target` of the function around it)
            FunctionKind::Arrow => ("(function(){(", ")})"),
            // (its text is the body of the class)
            FunctionKind::ClassFieldsInitializer => ("(class", ")"),
            _ => ("(", ")"), // a function, or the class of a constructor
        };
        let wrapped = format!("{open}{own}{close}");
        let before = open.len() as u32;
        if let Some(found) = find(wrapped, opts, at - f.source_start + before, look.clone()) {
            return Some((found, before, f.source_start));
        }
    }
    if text.len() > room {
        return None;
    }
    Some((find(text.to_owned(), opts, at, look)?, 0, 0))
}

/// Whether the method `own` has the name `#name`, so that it parses only in a class.
fn has_private_name(own: &str) -> bool {
    let head = own.split('(').next().unwrap_or_default();
    head.split(|c: char| c.is_whitespace() || c == '*' || c == '/')
        .any(|word| word.starts_with('#'))
}

#[cfg(test)]
thread_local! {
    /// Test only: the bytes that this thread gave to the parser for messages.
    static PARSED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// Parses `text` and looks for the node at `at`. `None`: the text does not parse, or it has no such node.
///
/// The parse is one like all others (H01 B2 and B3): layer 0 runs here, the rest on the front-end
/// worker of this thread. So a throw on a nearly full stack needs no room for a parse, and a call on
/// the worker itself runs there at once. A text over the cap of layer 0, and a thread that gets no
/// worker, have no answer.
fn find<T: Send + 'static>(
    text: String,
    opts: SourceOpts,
    at: u32,
    look: impl Fn(&Program<'_>, u32) -> Option<T> + Send + 'static,
) -> Option<T> {
    if crate::prescan::estimate(text.as_bytes(), opts.goal() == Goal::Module).depth > PRESCAN_CAP {
        return None;
    }
    #[cfg(test)]
    PARSED.set(PARSED.get() + text.len());
    let job = move || {
        crate::buffers::with(text.len(), |arena, _| {
            let program = crate::parse(arena, &text, opts).ok()?;
            look(&program, at)
        })
    };
    crate::l1::run(crate::l1::WORKER, job).ok()?
}

fn find_in(program: &Program<'_>, what: What, at: u32, nth: usize) -> Option<Option<SiteText>> {
    let mut finder = Finder {
        what,
        at,
        left: nth,
        iterated: Vec::new(),
        found: None,
    };
    finder.visit_program(program);
    finder
        .found
        .map(|t| t.filter(|t| t.text_len() <= MAX_SHOWN))
}

/// Looks for the node of the failed step. Only the nodes around `at` are visited.
struct Finder {
    what: What,
    at: u32,
    /// The nodes at the same place that come first.
    left: usize,
    /// The calls whose result an iteration takes: `...f()`, `for (x of f())`, `[x] = f()`.
    iterated: Vec<Span>,
    found: Option<Option<SiteText>>,
}

impl Finder {
    fn misses(&self, span: Span) -> bool {
        self.found.is_some() || self.at < span.start || span.end <= self.at
    }

    /// A node of the kind `what` at `start`: `text` if it is the one that failed.
    fn hit(&mut self, what: What, start: u32, text: impl FnOnce() -> Option<SiteText>) {
        if self.found.is_some() || self.what != what || self.at != start {
            return;
        }
        if self.left > 0 {
            self.left -= 1;
        } else {
            self.found = Some(text());
        }
    }

    /// A value `of` (its expression, or a name that V8 gives it) that goes into `pattern`.
    fn pattern(&mut self, start: u32, first: First, of: Option<String>) {
        self.hit(What::Coerce, start, || {
            Some(match first {
                First::Name(name) => SiteText::Property { name, of },
                First::Read(name) => SiteText::Read(name),
                First::Other => SiteText::Pattern { of },
            })
        });
    }

    fn binding(&mut self, p: &BindingPattern<'_>, of: Option<String>) {
        if let BindingPattern::ObjectPattern(o) = p {
            self.pattern(o.span.start, first_binding(o), of);
        }
    }

    /// `e` is the operand of an iteration: a call that fails there has a text of its own.
    fn iterates(&mut self, e: &Expression<'_>) {
        let e = e.without_parentheses();
        if let Expression::CallExpression(_) | Expression::TaggedTemplateExpression(_) = e {
            self.iterated.push(e.span());
        }
    }

    /// The call `span` of `callee`, at `at`.
    fn call(&mut self, span: Span, callee: &Expression<'_>, at: u32) {
        let iterated = self.iterated.contains(&span);
        self.hit(What::Call, at, || {
            Some(if iterated {
                SiteText::CallResult(iterated_text(callee))
            } else {
                SiteText::Operand(text_of(callee))
            })
        });
    }

    fn spread_arguments(&mut self, args: &[Argument<'_>]) {
        for (i, a) in args.iter().enumerate() {
            if let Argument::SpreadElement(s) = a {
                let only = i + 1 == args.len()
                    && !args[..i]
                        .iter()
                        .any(|a| matches!(a, Argument::SpreadElement(_)));
                self.hit(What::Iterate, s.span.start, || {
                    Some(if only {
                        SiteText::SpreadArgument(text_of(&s.argument))
                    } else {
                        match callee_of(s.argument.without_parentheses()) {
                            Some(callee) => SiteText::Callee(text_of(callee)),
                            None => SiteText::Value,
                        }
                    })
                });
            }
        }
    }
}

impl<'a> Visit<'a> for Finder {
    fn visit_expression(&mut self, e: &Expression<'a>) {
        if !self.misses(e.span()) {
            walk::walk_expression(self, e);
        }
    }

    fn visit_statement(&mut self, s: &oxc_ast::ast::Statement<'a>) {
        if !self.misses(s.span()) {
            walk::walk_statement(self, s);
        }
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        walk::walk_call_expression(self, c); // the calls in the callee run first
        self.spread_arguments(&c.arguments);
        let at = match c.callee.without_parentheses() {
            Expression::StaticMemberExpression(s) => s.property.span.start,
            // A direct eval has instructions of its own.
            Expression::Identifier(i) if i.name == "eval" && !c.optional => return,
            _ => c.span.start,
        };
        self.call(c.span, &c.callee, at);
    }

    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, t);
        self.call(t.span, &t.tag, t.span.start);
    }

    fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
        walk::walk_new_expression(self, n);
        self.spread_arguments(&n.arguments);
        self.hit(What::Construct, n.span.start, || {
            Some(SiteText::Operand(text_of(&n.callee)))
        });
    }

    fn visit_array_expression(&mut self, a: &ArrayExpression<'a>) {
        for e in &a.elements {
            if let ArrayExpressionElement::SpreadElement(s) = e {
                self.iterates(&s.argument);
            }
        }
        walk::walk_array_expression(self, a);
        for e in &a.elements {
            if let ArrayExpressionElement::SpreadElement(s) = e {
                self.hit(What::Iterate, s.span.start, || {
                    let e = s.argument.without_parentheses();
                    Some(match result_of(e) {
                        Some(callee) => SiteText::CallResult(iterated_text(callee)),
                        None => SiteText::Operand(iterated_text(e)),
                    })
                });
            }
        }
    }

    fn visit_yield_expression(&mut self, y: &YieldExpression<'a>) {
        walk::walk_yield_expression(self, y);
        if y.delegate
            && let Some(arg) = &y.argument
        {
            self.hit(What::Iterate, arg.span().start, || {
                Some(match arg.without_parentheses() {
                    Expression::StaticMemberExpression(_)
                    | Expression::ComputedMemberExpression(_)
                    | Expression::PrivateFieldExpression(_)
                    | Expression::CallExpression(_)
                    | Expression::NewExpression(_)
                    | Expression::AssignmentExpression(_)
                    | Expression::UpdateExpression(_)
                    | Expression::BinaryExpression(_)
                    | Expression::SequenceExpression(_) => {
                        SiteText::Operand(format!("yield* {VALUE}"))
                    }
                    _ => SiteText::Value,
                })
            });
        }
    }

    fn visit_for_of_statement(&mut self, f: &ForOfStatement<'a>) {
        if self.misses(f.span) {
            return;
        }
        self.iterates(&f.right);
        self.hit(What::Iterate, f.right.span().start, || {
            Some(looped(f.right.without_parentheses()))
        });
        if let ForStatementLeft::VariableDeclaration(d) = &f.left
            && let Some(d) = d.declarations.first()
        {
            self.binding(&d.id, Some(".for".into()));
            if let BindingPattern::ArrayPattern(a) = &d.id {
                self.hit(What::Iterate, a.span.start, || {
                    Some(SiteText::Operand(".for".into()))
                });
            }
        }
        walk::walk_for_of_statement(self, f);
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if self.misses(d.span) {
            return;
        }
        if let Some(init) = &d.init {
            if d.id.span().contains_inclusive(Span::empty(self.at)) {
                self.binding(&d.id, Some(text_of(init)));
            }
            if let BindingPattern::ArrayPattern(a) = &d.id {
                self.iterates(init);
                self.hit(What::Iterate, a.span.start, || Some(declared(init)));
            }
            if let BindingPattern::ObjectPattern(o) = &d.id {
                for p in &o.properties {
                    if let BindingPattern::ArrayPattern(a) = &p.value {
                        self.hit(What::Iterate, a.span.start, || {
                            Some(SiteText::Nested(text_of(init)))
                        });
                    }
                }
            }
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        if let AssignmentTarget::ObjectAssignmentTarget(o) = &a.left
            && self.at == o.span.start
        {
            self.pattern(o.span.start, first_target(o), Some(text_of(&a.right)));
        }
        if let AssignmentTarget::ArrayAssignmentTarget(_) = &a.left {
            self.iterates(&a.right);
        }
        walk::walk_assignment_expression(self, a);
    }

    fn visit_formal_parameter(&mut self, p: &FormalParameter<'a>) {
        if self.misses(p.span) {
            return;
        }
        // The value of a parameter with a default is a conditional for V8.
        let of = p.initializer.as_ref().map(|_| VALUE.repeat(3));
        self.binding(&p.pattern, of);
        walk::walk_formal_parameter(self, p);
    }

    fn visit_catch_parameter(&mut self, p: &CatchParameter<'a>) {
        self.binding(&p.pattern, Some(".catch".into()));
        walk::walk_catch_parameter(self, p);
    }

    // A pattern in a pattern: the steps read it as a property access does.
    fn visit_object_pattern(&mut self, o: &ObjectPattern<'a>) {
        let first = first_binding(o).read();
        self.pattern(o.span.start, first, None);
        walk::walk_object_pattern(self, o);
    }

    fn visit_object_assignment_target(&mut self, o: &ObjectAssignmentTarget<'a>) {
        let first = first_target(o).read();
        self.pattern(o.span.start, first, None);
        walk::walk_object_assignment_target(self, o);
    }

    fn visit_array_pattern(&mut self, a: &ArrayPattern<'a>) {
        self.hit(What::Iterate, a.span.start, || Some(SiteText::Value));
        walk::walk_array_pattern(self, a);
    }

    fn visit_array_assignment_target(&mut self, a: &ArrayAssignmentTarget<'a>) {
        self.hit(What::Iterate, a.span.start, || Some(SiteText::Value));
        walk::walk_array_assignment_target(self, a);
    }
}

/// The callee of a call.
fn callee_of<'e, 'a>(e: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    match e {
        Expression::CallExpression(c) => Some(&c.callee),
        Expression::NewExpression(n) => Some(&n.callee),
        _ => None,
    }
}

/// The same with a tagged template.
fn result_of<'e, 'a>(e: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    match e {
        Expression::TaggedTemplateExpression(t) => Some(&t.tag),
        e => callee_of(e),
    }
}

/// The operand of `for-of`.
fn looped(e: &Expression<'_>) -> SiteText {
    if let Some(callee) = result_of(e) {
        return SiteText::CallResult(iterated_text(callee));
    }
    match e {
        Expression::ChainExpression(c) => match &c.expression {
            oxc_ast::ast::ChainElement::CallExpression(c) => SiteText::Callee(text_of(&c.callee)),
            _ => SiteText::Value,
        },
        Expression::LogicalExpression(l) if !l.operator.is_coalesce() => SiteText::Value,
        Expression::ConditionalExpression(_) => SiteText::Value,
        // (V8 has another node for more than two)
        Expression::SequenceExpression(s) if s.expressions.len() != 2 => SiteText::Value,
        e => SiteText::Operand(iterated_text(e)),
    }
}

/// The initializer of `const [a] = init`. V8 shows the text only of an expression whose own
/// position is its start.
fn declared(init: &Expression<'_>) -> SiteText {
    match init.without_parentheses() {
        e @ (Expression::Identifier(_)
        | Expression::ThisExpression(_)
        | Expression::NullLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::ConditionalExpression(_)
        | Expression::AwaitExpression(_)
        | Expression::UnaryExpression(_)) => SiteText::Operand(iterated_text(e)),
        Expression::NewExpression(n) => SiteText::CallResult(iterated_text(&n.callee)),
        Expression::CallExpression(c) => match c.callee.without_parentheses() {
            e @ Expression::Identifier(_) => SiteText::CallResult(iterated_text(e)),
            _ => SiteText::Value,
        },
        _ => SiteText::Value,
    }
}

/// The first step of an object pattern.
enum First {
    /// A plain name or a literal key, with no default value.
    Name(String),
    /// The same with a default value, or with a target that is a property.
    Read(String),
    /// A computed key, a rest, or nothing.
    Other,
}

impl First {
    fn read(self) -> First {
        match self {
            First::Name(name) => First::Read(name),
            other => other,
        }
    }
}

fn first_binding(o: &ObjectPattern<'_>) -> First {
    let Some(p) = o.properties.first() else {
        return First::Other;
    };
    match key_name(&p.key) {
        Some(name) if matches!(p.value, BindingPattern::AssignmentPattern(_)) => First::Read(name),
        Some(name) => First::Name(name),
        None => First::Other,
    }
}

fn first_target(o: &ObjectAssignmentTarget<'_>) -> First {
    match o.properties.first() {
        None => First::Other,
        Some(AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id)) => {
            let name = id.binding.name.to_string();
            if id.init.is_some() {
                First::Read(name)
            } else {
                First::Name(name)
            }
        }
        Some(AssignmentTargetProperty::AssignmentTargetPropertyProperty(p)) => {
            let plain = matches!(
                &p.binding,
                AssignmentTargetMaybeDefault::AssignmentTargetIdentifier(_)
                    | AssignmentTargetMaybeDefault::ObjectAssignmentTarget(_)
                    | AssignmentTargetMaybeDefault::ArrayAssignmentTarget(_)
            );
            match key_name(&p.name) {
                Some(name) if plain => First::Name(name),
                Some(name) => First::Read(name),
                None => First::Other,
            }
        }
    }
}

/// The text of a key that is no expression in brackets.
fn key_name(key: &PropertyKey<'_>) -> Option<String> {
    Some(match key {
        PropertyKey::StaticIdentifier(i) => i.name.to_string(),
        PropertyKey::StaticStringLiteral(s) => s.value.display().to_string(),
        PropertyKey::StaticNumericLiteral(n) => {
            let mut p = Printer::default();
            p.number(n.value);
            p.out
        }
        _ => return None,
    })
}

fn text_of(e: &Expression<'_>) -> String {
    let mut p = Printer::default();
    p.expression(e);
    p.out
}

/// The text in the message of an iteration: V8 prints `f()` there as `f`.
fn iterated_text(e: &Expression<'_>) -> String {
    let mut p = Printer {
        bare: true,
        ..Printer::default()
    };
    p.expression(e);
    p.out
}

/// The number that a constant expression has, as V8's parser folds it. `depth`: the most levels to
/// look at, so that a long chain costs no more than its length.
fn constant(e: &Expression<'_>, depth: u32) -> Option<f64> {
    let depth = depth.checked_sub(1)?;
    match e.without_parentheses() {
        Expression::NumericLiteral(n) => Some(n.value),
        Expression::BinaryExpression(b) => {
            let (l, r) = (constant(&b.left, depth)?, constant(&b.right, depth)?);
            match b.operator {
                BinaryOperator::Addition => Some(l + r),
                BinaryOperator::Subtraction => Some(l - r),
                BinaryOperator::Multiplication => Some(l * r),
                BinaryOperator::Division => Some(l / r),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Prints an expression as V8's `CallPrinter`.
#[derive(Default)]
struct Printer {
    out: String,
    /// `f` for `f()` and `new f()`, else `f(...)`.
    bare: bool,
}

impl Printer {
    fn text(&mut self, s: &str) {
        self.out.push_str(s);
    }

    /// Number::toString: the shortest digits, as Rust gives them, in the notation of JS.
    fn number(&mut self, n: f64) {
        if n.is_infinite() {
            self.text(if n > 0.0 { "Infinity" } else { "-Infinity" });
        } else if n == 0.0 || n.is_nan() || (1e-6..1e21).contains(&n.abs()) {
            let _ = write!(self.out, "{n}");
        } else {
            let text = format!("{n:e}");
            self.text(&if n.abs() < 1.0 {
                text
            } else {
                text.replace('e', "e+")
            });
        }
    }

    /// The operands of a chain of one operator (`a + b + c`, `a && b && c`): one pair of brackets.
    fn chain<'e, 'a>(e: &'e Expression<'a>, op: &str, into: &mut Vec<&'e Expression<'a>>) {
        match e {
            Expression::BinaryExpression(b) if b.operator.as_str() == op => {
                Self::chain(&b.left, op, into);
                into.push(&b.right);
            }
            Expression::LogicalExpression(l) if l.operator.as_str() == op => {
                Self::chain(&l.left, op, into);
                into.push(&l.right);
            }
            _ => into.push(e),
        }
    }

    fn binary(&mut self, left: &Expression<'_>, op: &str, right: &Expression<'_>) {
        let mut parts = Vec::new();
        Self::chain(left, op, &mut parts);
        parts.push(right);
        self.list(&parts, op);
    }

    /// `(...)` after the callee of a call.
    fn arguments(&mut self) {
        if !self.bare {
            self.text("(...)");
        }
    }

    fn simple_target(&mut self, t: &SimpleAssignmentTarget<'_>) {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(i) => self.text(&i.name),
            t => match t.as_member_expression() {
                Some(m) => self.member(m),
                None => self.text(VALUE),
            },
        }
    }

    fn member(&mut self, m: &oxc_ast::ast::MemberExpression<'_>) {
        use oxc_ast::ast::MemberExpression as M;
        match m {
            M::StaticMemberExpression(s) => {
                self.object(&s.object, s.optional);
                self.text(".");
                self.text(&s.property.name);
            }
            M::ComputedMemberExpression(c) => {
                self.object(&c.object, c.optional);
                let key = c.expression.without_parentheses();
                let name = match key {
                    Expression::StringLiteral(s) => Some(s.value.display().to_string()),
                    Expression::TemplateLiteral(t) => {
                        t.single_quasi().map(|s| s.display().to_string())
                    }
                    _ => None,
                };
                if let Some(name) = name {
                    self.text(".");
                    self.text(&name);
                } else {
                    if c.optional {
                        self.text(".");
                    }
                    self.text("[");
                    self.expression(key);
                    self.text("]");
                }
            }
            M::PrivateFieldExpression(p) => {
                self.object(&p.object, p.optional);
                self.text("[#");
                self.text(&p.field.name);
                self.text("]");
            }
        }
    }

    fn object(&mut self, o: &Expression<'_>, optional: bool) {
        self.expression(o);
        if optional {
            self.text("?");
        }
    }

    fn expression(&mut self, e: &Expression<'_>) {
        match e {
            Expression::ParenthesizedExpression(p) => self.expression(&p.expression),
            Expression::Identifier(i) => self.text(&i.name),
            Expression::ThisExpression(_) => self.text("this"),
            Expression::NullLiteral(_) => self.text("null"),
            Expression::BooleanLiteral(b) => self.text(if b.value { "true" } else { "false" }),
            Expression::NumericLiteral(n) => self.number(n.value),
            Expression::StringLiteral(s) => {
                let _ = write!(self.out, "\"{}\"", s.value.display());
            }
            Expression::TemplateLiteral(t) => match t.single_quasi() {
                Some(s) => {
                    let _ = write!(self.out, "\"{}\"", s.display());
                }
                None => t.expressions.iter().for_each(|e| self.expression(e)),
            },
            Expression::RegExpLiteral(r) => {
                let _ = write!(self.out, "/{}/{}", r.regex.pattern.text, r.regex.flags);
            }
            Expression::ArrayExpression(a) => {
                self.text("[");
                for (i, e) in a.elements.iter().enumerate() {
                    if i > 0 {
                        self.text(",");
                    }
                    match e {
                        ArrayExpressionElement::SpreadElement(s) => {
                            self.text("(...");
                            self.expression(&s.argument);
                            self.text(")");
                        }
                        ArrayExpressionElement::Elision(_) => self.text(VALUE),
                        e => self.expression(e.to_expression()),
                    }
                }
                self.text("]");
            }
            Expression::ObjectExpression(o) => {
                self.text("{");
                o.properties.iter().for_each(|_| self.text(VALUE));
                self.text("}");
            }
            Expression::ConditionalExpression(_) => self.text(&VALUE.repeat(3)),
            Expression::UnaryExpression(u) => self.unary(u.operator, &u.argument),
            Expression::UpdateExpression(u) => {
                self.text("(");
                if u.prefix {
                    self.text(u.operator.as_str());
                }
                self.simple_target(&u.argument);
                if !u.prefix {
                    self.text(u.operator.as_str());
                }
                self.text(")");
            }
            Expression::BinaryExpression(b) => match b.operator {
                _ if let Some(n) = constant(e, 8) => self.number(n),
                BinaryOperator::Inequality | BinaryOperator::StrictInequality => {
                    let op = if b.operator == BinaryOperator::Inequality {
                        "=="
                    } else {
                        "==="
                    };
                    self.text("(!");
                    self.binary(&b.left, op, &b.right);
                    self.text(")");
                }
                op => self.binary(&b.left, op.as_str(), &b.right),
            },
            Expression::LogicalExpression(l) => {
                self.binary(&l.left, l.operator.as_str(), &l.right);
            }
            Expression::SequenceExpression(s) => {
                self.list(&s.expressions.iter().collect::<Vec<_>>(), ",");
            }
            Expression::AssignmentExpression(a) => match a.left.as_simple_assignment_target() {
                Some(t) => self.simple_target(t),
                None => self.text(VALUE),
            },
            Expression::CallExpression(c) => {
                self.expression(&c.callee);
                self.arguments();
            }
            Expression::TaggedTemplateExpression(t) => {
                self.expression(&t.tag);
                self.arguments();
            }
            Expression::NewExpression(n) if self.bare => self.expression(&n.callee),
            Expression::NewTarget(_) => self.text(".new.target"),
            e => match e.as_member_expression() {
                Some(m) => self.member(m),
                None => self.text(VALUE),
            },
        }
    }

    fn list(&mut self, parts: &[&Expression<'_>], op: &str) {
        self.text("(");
        for (i, e) in parts.iter().enumerate() {
            if i > 0 {
                self.text(" ");
                self.text(op);
                self.text(" ");
            }
            self.expression(e);
        }
        self.text(")");
    }

    fn unary(&mut self, op: UnaryOperator, e: &Expression<'_>) {
        if op == UnaryOperator::UnaryNegation
            && let Expression::NumericLiteral(_) = e.without_parentheses()
        {
            self.text("-");
            self.expression(e);
            return;
        }
        self.text("(");
        self.text(op.as_str());
        if op.is_keyword() {
            self.text(" ");
        }
        self.expression(e);
        self.text(")");
    }
}
