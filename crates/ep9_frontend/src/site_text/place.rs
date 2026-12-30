//! The place of an instruction in a stack trace, where V8 has another one than the position table.
//!
//! ```text
//!   code              position table      V8 (the column in node)
//!   (f)()  o['k']()   the first letter    `(` of the arguments, if no name stands before it
//!   f`x`              the first letter    the template
//!   o['k']            the key             `[`
//!   f().x   o?.x      the name            `.`, `?.`
//!   o.x (the first instruction of a statement)   the statement   the name
//!   o.x = v   o.x++   the first letter    the operator
//!   a + b   a in b    the first letter    the operator
//!   yield* v          `yield`, `v`        the last call or load of `v`, if it has none the statement
//!   o.p.x += 1        the first letter    the last call or load before it: `p`
//!   return x   return x.y++   if (x)      the statement, if it starts with that variable: V8 has no other
//!                     the variable        place yet. `let y = x` has the one of the value, `while (x)` and
//!                                         `() => x` the one that the expression has
//!   [a] = v   { a } = v   for (x of v)   ...v     see `Finder`
//! ```
//!
//! The position table stays as it is: the debugger, the messages and the shell read it. Only a program that
//! reads a stack trace pays: most places need a look at some bytes, the others a parse of the function
//! (`parsed`), once for each place, as the VM keeps the answers and has a limit for them.

use super::*;
use ep9_bytecode::RuntimeId;
use oxc_ast::ast::{
    ArrayPatternElement, ArrowFunctionExpression, BinaryExpression, ChainElement, Class,
    ComputedMemberExpression, DoWhileStatement, ForInStatement, ForStatement, ObjectExpression,
    ObjectPropertyKind, SimpleAssignmentTarget, Statement, StaticMemberExpression,
    UpdateExpression, WhileStatement, YieldExpression,
};

/// What the instruction does.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Step {
    /// A call: the calls before it that start at the same place.
    Call(usize),
    /// A load of the property with this name.
    Named(String),
    /// A load of a property with a key.
    Keyed,
    /// An operator with 2 operands: the ones after it that start at the same place. (Those before it can be
    /// gone: the compiler computes `1 + 2`.)
    Operator(usize),
    /// The end of an iteration's start, or a step of it.
    Iterate,
    /// The first step of an object pattern.
    Coerce,
    ForIn,
    /// The check that a variable has its value. `true`: the load of a global variable that begins a statement, so
    /// it has the position of the statement.
    Check(bool),
    /// The definition of a class.
    Class,
    /// The fields of a class are made.
    Fields,
    /// A store, or one of the other steps.
    Store,
}

impl Step {
    fn of(i: &ep9_bytecode::Instruction<'_>) -> Option<Step> {
        use Opcode as O;
        Some(match i.opcode {
            O::GetNamedProperty | O::GetNamedPropertyStar => Step::Named(String::new()),
            O::GetKeyedProperty => Step::Keyed,
            O::Add
            | O::Sub
            | O::Mul
            | O::Div
            | O::Mod
            | O::Exp
            | O::BitwiseOr
            | O::BitwiseXor
            | O::BitwiseAnd
            | O::ShiftLeft
            | O::ShiftRight
            | O::ShiftRightLogical
            | O::AddSmi
            | O::SubSmi
            | O::MulSmi
            | O::DivSmi
            | O::ModSmi
            | O::ExpSmi
            | O::BitwiseOrSmi
            | O::BitwiseXorSmi
            | O::BitwiseAndSmi
            | O::ShiftLeftSmi
            | O::ShiftRightSmi
            | O::ShiftRightLogicalSmi
            | O::TestEqual
            | O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual
            | O::TestInstanceOf
            | O::TestIn => Step::Operator(0),
            O::GetIterator | O::CreateArrayFromIterable => Step::Iterate,
            O::ToObject => Step::Coerce,
            O::ForInEnumerate | O::ForInPrepare | O::ForInNext => Step::ForIn,
            O::Construct
            | O::ConstructWithSpread
            | O::Throw
            | O::ReThrow
            | O::Inc
            | O::Dec
            | O::Negate
            | O::BitwiseNot
            | O::ToNumber
            | O::ToNumeric
            | O::ToString => return None,
            O::ThrowReferenceErrorIfHole => Step::Check(false),
            O::CallRuntime if i.unsigned(0) == RuntimeId::DefineClass as u32 => Step::Class,
            O::CallRuntime if i.unsigned(0) == RuntimeId::RunClassFieldsInitializer as u32 => {
                Step::Fields
            }
            op if What::of(op) == Some(What::Call) => Step::Call(0),
            _ => Step::Store,
        })
    }
}

/// The source offset that V8 gives the instruction of `function` that holds the bytecode offset `offset`.
/// `Some(None)`: the one of the position table, as far as this knows. `None`: only a parse can tell, and
/// `may_parse` is false.
pub fn trace_place(
    unit: &CompiledUnit,
    function: FunctionId,
    offset: u32,
    may_parse: bool,
) -> Option<Option<u32>> {
    place(unit, function, offset, may_parse).ok()
}

struct NeedsParse;

/// [`trace_place`]. (`Ok(None)` ends a search with no answer.)
fn place(
    unit: &CompiledUnit,
    function: FunctionId,
    offset: u32,
    may_parse: bool,
) -> Result<Option<u32>, NeedsParse> {
    let Some(asked) = asked(unit, function, offset) else {
        return Ok(None);
    };
    match asked {
        Asked::Known(place) => Ok(place),
        Asked::Before => Ok(None),
        Asked::Node { .. } if !may_parse => Err(NeedsParse),
        Asked::Node { step, at } => Ok(place_of_node(unit, function, step, at)),
    }
}

/// What the bytes tell.
enum Asked {
    Known(Option<u32>),
    /// The node of this step at this offset has the place.
    Node {
        step: Step,
        at: u32,
    },
    /// The step in front of it has the place ([`asked`] goes there).
    Before,
}

fn asked(unit: &CompiledUnit, function: FunctionId, offset: u32) -> Option<Asked> {
    let f = unit.functions.get(function.index())?;
    let here = f.positions.partition_point(|e| e.bytecode_offset <= offset);
    let (mut here, mut offset) = (here.checked_sub(1)?, offset);
    let mut before = None;
    // (`a(b(c()))` can be as deep as the parser lets it be, so this is a loop)
    loop {
        match asked_at(unit, f, here, offset) {
            Some(Asked::Before) => {
                here = here.checked_sub(1)?;
                offset = f.positions[here].bytecode_offset;
                before = Some(f.positions[here].source_offset);
            }
            // (the step before has the place of the position table)
            Some(Asked::Known(None)) | None => return Some(Asked::Known(before)),
            known => return known,
        }
    }
}

/// [`asked`] of the instruction of `f` that holds the bytecode offset `offset` and has the position entry `here`.
fn asked_at(
    unit: &CompiledUnit,
    f: &ep9_bytecode::Function,
    here: usize,
    offset: u32,
) -> Option<Asked> {
    let text = unit.source.as_deref()?;
    let entries: &[PositionEntry] = &f.positions;
    let at = entries[here].source_offset;
    let mut i = ep9_bytecode::decode_at(&f.bytecode, entries[here].bytecode_offset).ok()?;
    while i.next_offset() <= offset {
        i = ep9_bytecode::decode_at(&f.bytecode, i.next_offset()).ok()?;
    }
    let step = match Step::of(&i)? {
        Step::Call(_) => {
            let nth = Failed::of(f, offset)?.nth;
            match plain_call(text.as_bytes(), at as usize) {
                Some(place) if nth == 0 => return Some(Asked::Known(place.map(|p| p as u32))),
                _ => Step::Call(nth),
            }
        }
        Step::Named(_) => {
            let index = (0..i.operand_count()).find_map(|n| {
                (i.operand_kind(n) == ep9_bytecode::OperandKind::Const).then(|| i.unsigned(n))
            })?;
            let ep9_bytecode::Constant::String(name) = f.constants.get(index as usize)? else {
                return None;
            };
            let units = unit.string(*name).to_utf16();
            let name = String::from_utf16(&units).ok()?;
            if !entries[here].is_statement && plain_load(text.as_bytes(), at as usize) {
                return None;
            }
            Step::Named(name)
        }
        Step::Operator(_) => {
            let same = |i: &_| matches!(Step::of(i), Some(Step::Operator(_)));
            let after = entries[here + 1..]
                .iter()
                // (the next statement ends the expression: a function can have a megabyte of them)
                .take_while(|e| e.source_offset >= at && !e.is_statement)
                .filter(|e| e.source_offset == at)
                .filter_map(|e| ep9_bytecode::decode_at(&f.bytecode, e.bytecode_offset).ok())
                .filter(same);
            Step::Operator(after.count())
        }
        Step::Store if i.opcode == Opcode::LdaGlobal => {
            let begins = entries[here].is_statement;
            // V8 gives the callee of `x()` no place of its own: it has the one of the step before, if the bytes
            // tell that this is in the same statement.
            let end = plain::word_end(text.as_bytes(), at as usize);
            let is_callee = text.get(end..)?.trim_start().starts_with('(')
                && !text.get(..at as usize)?.trim_end().ends_with("new");
            if !begins && is_callee {
                let before = entries[here.checked_sub(1)?].source_offset;
                let between = text.get(before as usize..at as usize)?;
                return (!between.contains([';', '{', '}', '\n'])).then_some(Asked::Before);
            }
            Step::Check(begins)
        }
        other => other,
    };
    Some(Asked::Node { step, at })
}

fn place_of_node(unit: &CompiledUnit, function: FunctionId, step: Step, at: u32) -> Option<u32> {
    let text = unit.source.as_deref()?;
    let f = unit.functions.get(function.index())?;
    let own = (f.source_end - f.source_start) as usize;
    let most = most_text(if function.0 == 0 { text.len() } else { own });
    let (place, open, start) = parsed(unit, text, f, function, at, most, move |p, at| {
        let mut finder = Finder {
            text: p.source_text,
            step: step.clone(),
            at,
            found: None,
            operators: Vec::new(),
            reads_target: false,
            statement: None,
            limit: 0,
        };
        finder.visit_program(p);
        if let Step::Operator(after) = finder.step {
            let n = finder.operators.len().checked_sub(after + 1)?;
            finder.found = Some(finder.operators[n]);
        }
        finder.found?
    })?;
    (place + start).checked_sub(open)
}

/// The longest text that is parsed for one place, and the bytes of long texts (over [`MAX_TEXT`]) that a
/// thread parses at most: 50 to 100 ms. The top level of a large file is one long function.
const MAX_LONG: usize = 1 << 18;
const LONG_TEXTS: usize = 1 << 22;

thread_local! {
    static LONG_LEFT: core::cell::Cell<usize> = const { core::cell::Cell::new(LONG_TEXTS) };
}

/// The most bytes to parse for a place in a function with a text of `len` bytes.
fn most_text(len: usize) -> usize {
    let left = LONG_LEFT.get();
    if len <= MAX_TEXT || len > MAX_LONG.min(left) {
        return MAX_TEXT;
    }
    LONG_LEFT.set(left - len);
    len
}

/// The words that V8's scanner does not take as the name of a call (`o.catch()`).
fn is_keyword(word: &[u8]) -> bool {
    let word = core::str::from_utf8(word).unwrap_or_default();
    plain::RESERVED.contains(&word) && !matches!(word, "let" | "await" | "yield" | "super")
}

/// The place of a call from the bytes at the position `at`: `f(` and `.f(` have none of their own,
/// `.catch(` has the one of `(`. The outer `None`: these bytes do not tell.
fn plain_call(t: &[u8], at: usize) -> Option<Option<usize>> {
    let end = plain::word_end(t, at);
    if end == at || t.get(end) != Some(&b'(') {
        return None;
    }
    let is_name = !is_keyword(&t[at..end]);
    // (a name of a variable is no keyword: `function(` is not a call of this place)
    (is_name || at > 0 && t[at - 1] == b'.').then_some((!is_name).then_some(end))
}

/// Whether the name at `at` is the last one of `a.b.name`, with no call before it.
fn plain_load(t: &[u8], at: usize) -> bool {
    let mut start = at;
    loop {
        if start == 0 || t[start - 1] != b'.' {
            return start < at
                && start
                    .checked_sub(1)
                    .is_none_or(|i| !matches!(t[i], b'?' | b'.'));
        }
        let word = plain::word_start(t, start - 1);
        if word == start - 1 {
            return false;
        }
        start = word;
    }
}

/// The first byte at or after `i` that is no space and in no comment.
fn skip(t: &str, i: u32) -> u32 {
    let mut rest = t.get(i as usize..).unwrap_or_default();
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        rest = if let Some(line) = rest.strip_prefix("//") {
            let end = line.find(['\n', '\r', '\u{2028}', '\u{2029}']);
            &line[end.unwrap_or(line.len())..]
        } else if let Some(block) = rest.strip_prefix("/*") {
            block.find("*/").map_or("", |end| &block[end + 2..])
        } else {
            return (t.len() - rest.len()) as u32;
        };
    }
}

/// Looks for the node of the step. `found`: the inner `None` is a node whose place is not known.
struct Finder<'t> {
    text: &'t str,
    step: Step,
    at: u32,
    found: Option<Option<u32>>,
    /// The places of the operators whose first operand starts at `at`, in the order of their steps.
    operators: Vec<Option<u32>>,
    /// The assignment around the target that is visited reads it first (`o.x += 1`).
    reads_target: bool,
    /// The start of the statement that is visited, if its value is a `yield*`, or a statement of another kind.
    statement: Option<u32>,
    /// The end of the statement that starts at `at`.
    limit: u32,
}

impl Finder<'_> {
    fn misses(&self, span: Span) -> bool {
        // The first instruction of a statement has the place of the statement, so the node can stand after.
        let before = match self.step {
            Step::Named(_) => false,
            Step::Check(true) => span.start > self.at.max(self.limit),
            _ => self.at < span.start,
        };
        self.found.is_some() || before || span.end <= self.at
    }

    fn hit(&mut self, start: u32, place: impl FnOnce(&Self) -> Option<u32>) {
        if self.found.is_none() && self.at == start {
            self.found = Some(place(self));
        }
    }

    /// The byte `what` that comes next at `i`, but for spaces, comments and `?.`.
    fn next(&self, i: u32, what: &str) -> Option<u32> {
        let i = skip(self.text, i);
        let rest = self.text.get(i as usize..)?;
        if rest.starts_with(what) {
            return Some(i);
        }
        let i = skip(self.text, rest.strip_prefix("?.").map(|_| i + 2)?);
        self.text.get(i as usize..)?.starts_with(what).then_some(i)
    }

    /// The place of a call with the callee `f`, by the last word before `(`.
    fn call(&self, f: &Expression<'_>, optional: bool) -> Option<u32> {
        let name = match f {
            Expression::Identifier(i) => Some(i.span),
            Expression::StaticMemberExpression(s) => Some(s.property.span),
            Expression::Super(s) => Some(s.span),
            Expression::ChainExpression(_) | Expression::ParenthesizedExpression(_) => None,
            _ => None,
        };
        if let Some(name) = name
            && !optional
            && !is_keyword(name.source_text(self.text).as_bytes())
        {
            return Some(name.start);
        }
        self.next(f.span().end, "(")
    }

    /// The place of a load of the property `s`.
    fn named(&self, s: &StaticMemberExpression<'_>) -> Option<u32> {
        if s.optional || follows_call(&s.object) {
            let dot = skip(self.text, s.object.span().end);
            return Some(dot);
        }
        Some(s.property.span.start)
    }

    fn keyed(&self, c: &ComputedMemberExpression<'_>) -> Option<u32> {
        self.next(c.object.span().end, "[")
    }

    /// The place of the value of `e`, if it is one of the plain ones.
    fn value(&self, e: &Expression<'_>) -> Option<u32> {
        match e.without_parentheses() {
            Expression::StaticMemberExpression(s) => self.named(s),
            Expression::ComputedMemberExpression(c) => self.keyed(c),
            Expression::CallExpression(c) => self.call(&c.callee, c.optional),
            Expression::BinaryExpression(b) => self.next(b.left.span().end, b.operator.as_str()),
            Expression::TaggedTemplateExpression(t) => Some(t.quasi.span.start),
            Expression::PrivateFieldExpression(_)
            | Expression::ChainExpression(_)
            | Expression::LogicalExpression(_)
            | Expression::SequenceExpression(_)
            | Expression::AssignmentExpression(_)
            | Expression::UpdateExpression(_) => None,
            e => Some(e.span().start),
        }
    }

    /// [`Finder::value`] of an operand whose code has a place of its own: a literal has none.
    fn operand(&self, e: &Expression<'_>) -> Option<u32> {
        let is_literal = matches!(
            e.without_parentheses(),
            Expression::NumericLiteral(_)
                | Expression::StringLiteral(_)
                | Expression::BigIntLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
        );
        if is_literal { None } else { self.value(e) }
    }

    /// The place of the last call or load that `e` runs.
    fn last(&self, e: &Expression<'_>) -> Option<u32> {
        match e.without_parentheses() {
            Expression::ConditionalExpression(c) => self.last(&c.consequent),
            Expression::LogicalExpression(l) => self.last(&l.left),
            Expression::SequenceExpression(s) => self.last(s.expressions.last()?),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(c) => self.call(&c.callee, c.optional),
                ChainElement::StaticMemberExpression(s) => self.named(s),
                ChainElement::ComputedMemberExpression(c) => self.keyed(c),
                _ => None,
            },
            e @ (Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::CallExpression(_)
            | Expression::NewExpression(_)
            | Expression::TaggedTemplateExpression(_)) => self.value(e),
            Expression::Identifier(_)
            | Expression::NullLiteral(_)
            | Expression::ThisExpression(_) => Some(self.statement.unwrap_or(e.span().start)),
            _ => None,
        }
    }

    /// [`Finder::last`] of an expression that is a call or a load.
    fn last_step(&self, e: &Expression<'_>) -> Option<u32> {
        let is_step = matches!(
            e.without_parentheses(),
            Expression::StaticMemberExpression(_)
                | Expression::ComputedMemberExpression(_)
                | Expression::CallExpression(_)
                | Expression::NewExpression(_)
                | Expression::TaggedTemplateExpression(_)
                | Expression::ChainExpression(_)
        );
        if is_step { self.last(e) } else { None }
    }

    /// The place that the expression `e` has in V8.
    fn position(&self, e: &Expression<'_>) -> Option<u32> {
        match e.without_parentheses() {
            Expression::UpdateExpression(u) if u.prefix => self.target(&u.argument),
            Expression::UpdateExpression(u) => Some(u.span.end - 2),
            Expression::AssignmentExpression(a) => {
                self.next(a.left.span().end, a.operator.as_str())
            }
            Expression::LogicalExpression(l) => self.next(l.left.span().end, l.operator.as_str()),
            e => self.value(e),
        }
    }

    /// Whether the code of `e` begins with the load of the step, and that has no place of its own: a variable that has
    /// no value yet, or `x.y` of `x.y += 1`.
    fn begins(&self, e: &Expression<'_>) -> bool {
        let target = |t: &SimpleAssignmentTarget<'_>, start: u32, reads: bool| {
            let object = match t {
                SimpleAssignmentTarget::StaticMemberExpression(s) => &s.object,
                SimpleAssignmentTarget::ComputedMemberExpression(c) => &c.object,
                _ => return false,
            };
            let is_plain = matches!(
                object.without_parentheses(),
                Expression::Identifier(_) | Expression::ThisExpression(_)
            );
            let is_load = matches!(self.step, Step::Named(_) | Step::Keyed);
            self.begins(object) || reads && is_plain && is_load && self.at == start
        };
        match e.without_parentheses() {
            Expression::Identifier(i) => match self.step {
                Step::Check(true) => {
                    self.at == i.span.start || self.at < i.span.start && i.span.end <= self.limit
                }
                Step::Check(false) => self.at == i.span.start,
                _ => false,
            },
            Expression::StaticMemberExpression(s) => self.begins(&s.object),
            Expression::ComputedMemberExpression(c) => self.begins(&c.object),
            Expression::CallExpression(c) => self.begins(&c.callee),
            Expression::NewExpression(n) => self.begins(&n.callee),
            Expression::BinaryExpression(b) => self.begins(&b.left),
            Expression::LogicalExpression(l) => self.begins(&l.left),
            Expression::ConditionalExpression(c) => self.begins(&c.test),
            Expression::UnaryExpression(u) => self.begins(&u.argument),
            Expression::UpdateExpression(u) if u.prefix => {
                target(&u.argument, u.argument.span().start, true)
            }
            Expression::UpdateExpression(u) => target(&u.argument, u.span.start, true),
            Expression::AssignmentExpression(a) => {
                let reads = !a.operator.is_assign();
                let left = a.left.as_simple_assignment_target();
                let is_variable = matches!(
                    left,
                    Some(SimpleAssignmentTarget::AssignmentTargetIdentifier(_))
                );
                left.is_some_and(|t| target(t, a.span.start, reads))
                    || is_variable && !reads && self.begins(&a.right)
            }
            Expression::SequenceExpression(s) => {
                s.expressions.first().is_some_and(|e| self.begins(e))
            }
            Expression::TaggedTemplateExpression(t) => self.begins(&t.tag),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(c) => self.begins(&c.callee),
                ChainElement::StaticMemberExpression(s) => self.begins(&s.object),
                ChainElement::ComputedMemberExpression(c) => self.begins(&c.object),
                _ => false,
            },
            Expression::ArrayExpression(a) => match a.elements.first() {
                Some(ArrayExpressionElement::SpreadElement(s)) => self.begins(&s.argument),
                _ => false,
            },
            Expression::ObjectExpression(o) => match o.properties.first() {
                Some(ObjectPropertyKind::SpreadProperty(s)) => self.begins(&s.argument),
                _ => false,
            },
            _ => false,
        }
    }

    /// Before the visit of `e`, the first expression of a statement for which V8 notes the place `place`.
    fn starts(&mut self, e: &Expression<'_>, place: Option<u32>) {
        if self.found.is_none() && place.is_some() && self.begins(e) {
            self.found = Some(place);
        }
    }

    /// `name` is the property of the step [`Step::Named`], and the load of it, which starts at `start` and
    /// has the position `at`, is the one of the step.
    fn is_load(&self, name: &str, start: u32, at: u32) -> bool {
        // (a statement has no position in the middle of a member expression)
        matches!(&self.step, Step::Named(n) if n == name) && (at == self.at || start >= self.at)
    }

    fn target(&self, t: &SimpleAssignmentTarget<'_>) -> Option<u32> {
        Some(match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(i) => i.span.start,
            SimpleAssignmentTarget::StaticMemberExpression(s) => s.property.span.start,
            SimpleAssignmentTarget::PrivateFieldExpression(p) => p.field.span.start,
            t => t.span().end - 1,
        })
    }

    fn first_of_pattern(o: &ObjectPattern<'_>) -> Option<u32> {
        match o.properties.first() {
            Some(p) if p.key.is_expression() => Some(o.span.start),
            Some(p) => binding_place(&p.value),
            None => Some(o.rest.as_ref()?.argument.span().start),
        }
    }

    fn first_of_target(&self, o: &ObjectAssignmentTarget<'_>) -> Option<u32> {
        match o.properties.first() {
            Some(AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i)) => {
                Some(i.span.start)
            }
            Some(AssignmentTargetProperty::AssignmentTargetPropertyProperty(p)) => {
                match &p.binding {
                    AssignmentTargetMaybeDefault::ObjectAssignmentTarget(o) => Some(o.span.start),
                    AssignmentTargetMaybeDefault::ArrayAssignmentTarget(a) => Some(a.span.start),
                    AssignmentTargetMaybeDefault::AssignmentTargetIdentifier(i) => {
                        Some(i.span.start)
                    }
                    _ => None,
                }
            }
            None => None,
        }
    }

    fn arguments(&mut self, args: &[Argument<'_>], call: Option<u32>) {
        for (i, a) in args.iter().enumerate() {
            if let Argument::SpreadElement(s) = a {
                let is_only = i + 1 == args.len()
                    && !args[..i]
                        .iter()
                        .any(|a| matches!(a, Argument::SpreadElement(_)));
                self.hit(s.span.start, |f| {
                    if is_only { call } else { f.value(&s.argument) }
                });
            }
        }
    }
}

/// The place of the first property of an object pattern.
fn binding_place(p: &BindingPattern<'_>) -> Option<u32> {
    Some(match p {
        BindingPattern::AssignmentPattern(a) => return binding_place(&a.left),
        p => p.span().start,
    })
}

/// Whether the value of `e` is the one of a `yield`.
fn is_yield(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::YieldExpression(_) => true,
        Expression::AssignmentExpression(a) => is_yield(&a.right),
        _ => false,
    }
}

/// Whether V8 parses what follows `e` as the rest of a call (`f().x`, `a?.b.x`): a load has then the place
/// of its dot.
fn follows_call(e: &Expression<'_>) -> bool {
    match e {
        Expression::CallExpression(_) => true,
        Expression::StaticMemberExpression(s) => s.optional || follows_call(&s.object),
        Expression::ComputedMemberExpression(c) => c.optional || follows_call(&c.object),
        Expression::PrivateFieldExpression(p) => p.optional || follows_call(&p.object),
        Expression::TaggedTemplateExpression(t) => follows_call(&t.tag),
        _ => false,
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_expression(&mut self, e: &Expression<'a>) {
        // (the code of another function has positions of its own)
        let is_other = matches!(
            e,
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
        ) && self.at < e.span().start;
        if !self.misses(e.span()) && !is_other {
            walk::walk_expression(self, e);
        }
    }

    fn visit_statement(&mut self, s: &Statement<'a>) {
        if !self.misses(s.span()) {
            if s.span().start == self.at {
                self.limit = s.span().end;
            }
            let value = match s {
                Statement::ExpressionStatement(s) => Some(&s.expression),
                Statement::ReturnStatement(s) => s.argument.as_ref(),
                _ => None,
            };
            self.statement = value.is_none_or(is_yield).then_some(s.span().start);
            let first = match s {
                Statement::ThrowStatement(s) => Some(&s.argument),
                Statement::IfStatement(s) => Some(&s.test),
                Statement::SwitchStatement(s) => Some(&s.discriminant),
                _ => value,
            };
            if let Some(e) = first {
                self.starts(e, Some(s.span().start));
            }
            walk::walk_statement(self, s);
        }
    }

    fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
        self.starts(&s.test, self.position(&s.test));
        walk::walk_while_statement(self, s);
    }

    fn visit_do_while_statement(&mut self, s: &DoWhileStatement<'a>) {
        self.starts(&s.test, self.position(&s.test));
        walk::walk_do_while_statement(self, s);
    }

    fn visit_for_statement(&mut self, s: &ForStatement<'a>) {
        for e in [&s.test, &s.update].into_iter().flatten() {
            self.starts(e, self.position(e));
        }
        walk::walk_for_statement(self, s);
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        if let Some(e) = f.get_expression() {
            self.starts(e, self.position(e));
        }
        walk::walk_arrow_function_expression(self, f);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        walk::walk_call_expression(self, c); // the calls in the callee run first
        if self.step == Step::Iterate {
            let place = self.call(&c.callee, c.optional);
            return self.arguments(&c.arguments, place);
        }
        let start = match c.callee.without_parentheses() {
            Expression::StaticMemberExpression(s) => s.property.span.start,
            // A direct eval has instructions of its own.
            Expression::Identifier(i) if i.name == "eval" && !c.optional => return,
            _ => c.span.start,
        };
        self.nth_call(start, |f| f.call(&c.callee, c.optional));
    }

    fn visit_yield_expression(&mut self, y: &YieldExpression<'a>) {
        walk::walk_yield_expression(self, y);
        if let Some(e) = y.argument.as_ref().filter(|_| y.delegate) {
            match self.step {
                Step::Call(_) => self.hit(y.span.start, |f| f.last(e)),
                Step::Iterate => self.hit(e.span().start, |f| f.last(e)),
                _ => {}
            }
        }
    }

    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        walk::walk_tagged_template_expression(self, t);
        self.nth_call(t.span.start, |_| Some(t.quasi.span.start));
    }

    fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
        walk::walk_new_expression(self, n);
        if self.step == Step::Iterate {
            self.arguments(&n.arguments, Some(n.span.start));
        }
    }

    fn visit_static_member_expression(&mut self, s: &StaticMemberExpression<'a>) {
        walk::walk_static_member_expression(self, s);
        if self.found.is_none()
            && self.is_load(&s.property.name, s.span.start, s.property.span.start)
        {
            self.found = Some(self.named(s));
        }
    }

    fn visit_computed_member_expression(&mut self, c: &ComputedMemberExpression<'a>) {
        walk::walk_computed_member_expression(self, c);
        let start = c.expression.span().start;
        let is_it = match &c.expression {
            Expression::StringLiteral(s) if self.step != Step::Keyed => {
                self.is_load(&s.value.display().to_string(), c.span.start, start)
            }
            _ => self.step == Step::Keyed && self.at == start,
        };
        if is_it && self.found.is_none() {
            self.found = Some(self.keyed(c));
        }
    }

    fn visit_binary_expression(&mut self, b: &BinaryExpression<'a>) {
        walk::walk_binary_expression(self, b);
        let is_strict = matches!(
            b.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        if matches!(self.step, Step::Operator(_)) && b.span.start == self.at && !is_strict {
            let place = self.next(b.left.span().end, b.operator.as_str());
            self.operators.push(place);
        }
    }

    // A target is no load, and if it is one too, V8 gives it no place of its own.
    fn visit_simple_assignment_target(&mut self, t: &SimpleAssignmentTarget<'a>) {
        let reads = core::mem::take(&mut self.reads_target);
        let (load, before) = match t {
            SimpleAssignmentTarget::StaticMemberExpression(s) => {
                self.visit_expression(&s.object);
                let is_it = self.is_load(&s.property.name, s.span.start, s.property.span.start);
                (is_it, self.last_step(&s.object))
            }
            SimpleAssignmentTarget::ComputedMemberExpression(c) => {
                self.visit_expression(&c.object);
                self.visit_expression(&c.expression);
                let start = c.expression.span().start;
                let is_it = match &c.expression {
                    Expression::StringLiteral(s) if self.step != Step::Keyed => {
                        self.is_load(&s.value.display().to_string(), c.span.start, start)
                    }
                    _ => self.step == Step::Keyed && self.at == start,
                };
                let before = self.last_step(&c.expression);
                (is_it, before.or_else(|| self.last_step(&c.object)))
            }
            t => return walk::walk_simple_assignment_target(self, t),
        };
        if reads && load && self.found.is_none() {
            self.found = Some(before);
        }
    }

    fn visit_object_expression(&mut self, o: &ObjectExpression<'a>) {
        walk::walk_object_expression(self, o);
        if self.step == Step::Store {
            for p in &o.properties {
                if let ObjectPropertyKind::SpreadProperty(s) = p {
                    self.hit(s.span.start, |f| f.value(&s.argument));
                }
            }
        }
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        walk::walk_class(self, c);
        // (the default constructor: its table has the body)
        if self.step == Step::Fields {
            self.hit(c.body.span.start, |_| Some(c.span.start));
        }
        if self.step == Step::Class
            && let Some(parent) = &c.heritage
        {
            self.hit(c.span.start, |f| f.operand(&parent.expression));
        }
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        self.reads_target = !a.operator.is_assign();
        walk::walk_assignment_expression(self, a);
        match self.step {
            Step::Operator(_) if a.span.start == self.at && !a.operator.is_assign() => {
                let place = self.operand(&a.right);
                self.operators.push(place);
            }
            Step::Check(_)
                if !matches!(a.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                    || !a.operator.is_assign() => {}
            Step::Store | Step::Check(_) => {
                self.hit(a.span.start, |f| {
                    f.next(a.left.span().end, a.operator.as_str())
                });
            }
            Step::Iterate if let AssignmentTarget::ArrayAssignmentTarget(t) = &a.left => {
                self.hit(t.span.start, |f| f.next(t.span.end, "="));
            }
            _ => {}
        }
    }

    fn visit_update_expression(&mut self, u: &UpdateExpression<'a>) {
        self.reads_target = true;
        walk::walk_update_expression(self, u);
        if u.prefix && self.found == Some(None) {
            self.found = Some(Some(u.span.start));
        }
        if self.step == Step::Store {
            let start = if u.prefix {
                u.argument.span().start
            } else {
                u.span.start
            };
            self.hit(start, |f| {
                if u.prefix {
                    f.target(&u.argument)
                } else {
                    Some(u.span.end - 2)
                }
            });
        }
    }

    fn visit_array_expression(&mut self, a: &ArrayExpression<'a>) {
        walk::walk_array_expression(self, a);
        // (the calls of `next` for a spread that is not the first element)
        if matches!(self.step, Step::Iterate | Step::Call(_) | Step::Store) {
            for e in &a.elements {
                if let ArrayExpressionElement::SpreadElement(s) = e {
                    self.hit(s.span.start, |f| f.value(&s.argument));
                }
            }
        }
    }

    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if self.misses(d.span) {
            return;
        }
        self.statement = d
            .init
            .as_ref()
            .filter(|e| is_yield(e))
            .map(|e| e.span().start);
        if d.span.start == self.at {
            self.limit = d.span.end;
        }
        if let Some(init) = &d.init {
            self.starts(init, Some(init.span().start));
        }
        walk::walk_variable_declarator(self, d);
        if let (BindingPattern::ArrayPattern(a), Some(init)) = (&d.id, &d.init) {
            match self.step {
                Step::Iterate => self.hit(a.span.start, |f| f.value(init)),
                // The step for one element.
                Step::Call(nth) => self.hit(a.span.start, |_| match a.elements.get(nth)? {
                    ArrayPatternElement::Elision(_) => None,
                    e => Some(e.span().start),
                }),
                _ => {}
            }
        }
    }

    fn visit_object_pattern(&mut self, o: &ObjectPattern<'a>) {
        match self.step {
            Step::Coerce => self.hit(o.span.start, |_| Self::first_of_pattern(o)),
            // `{ a: b }`: the load of `a` has the place of `b`.
            Step::Named(_) => {
                for p in &o.properties {
                    self.hit(p.span.start, |_| binding_place(&p.value));
                }
            }
            _ => {}
        }
        walk::walk_object_pattern(self, o);
    }

    fn visit_object_assignment_target(&mut self, o: &ObjectAssignmentTarget<'a>) {
        if self.step == Step::Coerce {
            self.hit(o.span.start, |f| f.first_of_target(o));
        }
        // The load of a property that goes into `o.x`: the place of the target.
        for p in &o.properties {
            if let AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) = p
                && matches!(self.step, Step::Named(_))
            {
                self.hit(p.span.start, |_| Some(p.binding.span().start));
            }
        }
        walk::walk_object_assignment_target(self, o);
    }

    fn visit_for_of_statement(&mut self, s: &ForOfStatement<'a>) {
        self.starts(&s.right, self.position(&s.right));
        if self.step == Step::Iterate {
            self.hit(s.right.span().start, |f| f.value(&s.right));
        }
        // The step of the iterator.
        if matches!(self.step, Step::Call(_) | Step::Store) {
            self.hit(s.span.start, |_| {
                Some(match &s.left {
                    ForStatementLeft::VariableDeclaration(d) => d.declarations.first()?.span.start,
                    left => left.span().start,
                })
            });
        }
        walk::walk_for_of_statement(self, s);
    }

    fn visit_for_in_statement(&mut self, s: &ForInStatement<'a>) {
        self.starts(&s.right, self.position(&s.right));
        if self.step == Step::ForIn {
            self.hit(s.span.start, |f| f.value(&s.right));
        }
        walk::walk_for_in_statement(self, s);
    }
}

impl Finder<'_> {
    /// The call at `start`: `place` if it is the one of the step.
    fn nth_call(&mut self, start: u32, place: impl FnOnce(&Self) -> Option<u32>) {
        if self.found.is_some() || self.at != start {
            return;
        }
        match &mut self.step {
            Step::Call(0) => self.found = Some(place(self)),
            Step::Call(before) => *before -= 1,
            _ => {}
        }
    }
}
