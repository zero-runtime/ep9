//! Enums: the constants of the members, the scope function, and the reads `E.A`.
//!
//! ```text
//! enum E { A, B = A | 2, C = "c", D = f() }
//!   var E = function (E) {
//!     E[E.A = 0] = "A"; E[E.B = 2] = "B"; E.C = "c"; E[E.D = f()] = "D"; return E;
//!   }(E || {});
//! enum E { F = 9 }              a second block of the same enum
//!   (function (E) { E[E.F = 9] = "F"; })(E);
//! E.B                           a read: [member, constant] in a marker node (`Enums::read`)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | E1 | The declaration is `var` at the top level of a file and `let` in any other list | node |
//! | E2 | A member that is a constant string has no reverse name | TypeScript |
//! | E3 | A member with no initializer is the one before plus 1; after a member that is no constant number it is `void 0` | node; TypeScript reports it |
//! | E4 | `const c = 5; enum E { A = c }`: `A` is no constant for the compiler | node |
//! | E5 | A read `E.A` or `E["A"]` of a constant member gives the constant, for a `const enum` and for every other. Not as the callee of a call or in `delete`, also in parentheses, not after `?.`, and not a string above [`TEXT_MAX`] | node; the read works before the enum does |
//! | E6 | The read gives the constant only if its `E` is the binding of the enum, which BytecodeGen asks the scope pass | an inner `E` can hide it |
//! | E7 | The constants are those of the VM: `%`, `**` and ToString of a number go through `ep9_math`, ToInt32 is that of `ep9_value`, as at run time | H36 |
//! | E8 | In an initializer that is no constant, a member (`B`, `E.B`) is read from the object: it can stand later, and then it is undefined. `import x = E.B` reads the object too | TypeScript, node |
//!
//! Step 1 (`erase.rs`) goes by names. It leaves an enum to step 2 (`names.rs`), which has the
//! scopes of the whole program, when names are not enough: an initializer that reads another enum
//! or has a function in it, and an enum that shares its name with a namespace or stands in one (also
//! in a function or a block there).

use std::collections::{HashMap, HashSet};

use ep9_value::to_int32;
use oxc_allocator::{ArenaVec, TakeIn};
use oxc_ast::ast::{
    AssignmentTarget, BinaryOperator, ComputedMemberExpression, Declaration, Expression,
    IdentifierReference, Statement, TSEnumDeclaration, TSEnumMemberName,
    TSTypeParameterInstantiation, UnaryOperator, VariableDeclarationKind,
};
use oxc_ast_visit::{VisitJs, walk_js};
use oxc_span::{GetSpan, Span};

use super::build::{Build, ScopeCall, after};
use super::erase::enum_of;
use crate::depth::AST_CAP;
use crate::l1;

/// What the compiler knows of a member.
#[derive(Clone, Copy, Debug)]
pub(super) enum Value<'a> {
    Number(f64),
    Text(&'a str),
    /// A constant string that the program makes: a long one, or one with a lone surrogate.
    LateText,
    Unknown,
}

impl<'a> Value<'a> {
    /// The constant as an expression.
    pub(super) fn literal(self, span: Span, b: Build<'a>) -> Option<Expression<'a>> {
        match self {
            Self::Number(v) => Some(Expression::new_numeric_literal(span, v, None, &b.ast())),
            Self::Text(v) => Some(Expression::new_string_literal(span, v, None, &b.ast())),
            _ => None,
        }
    }

    fn is_text(self) -> bool {
        matches!(self, Self::Text(_) | Self::LateText)
    }

    fn next(self) -> Self {
        match self {
            Self::Number(v) => Self::Number(v + 1.0),
            _ => Self::Unknown,
        }
    }
}

/// The longest string that a read gets as its constant, in bytes. Each `+` can double a string, so 25
/// short members would make one of 512 MB, and the unit hashes the string of each read (without a
/// limit 5,000 reads of 4 MB took 2.2 s). The program makes a longer one: there `+` copies nothing.
const TEXT_MAX: usize = 1024;

/// What the names in an initializer mean, with the `tables` so far.
pub(super) trait Names<'a> {
    /// `id` is a member of the enum itself.
    fn member(&mut self, tables: &[Table<'a>], id: &IdentifierReference<'a>) -> Option<Value<'a>>;
    /// `id.name`, where `id` is an enum.
    fn of_enum(
        &mut self,
        tables: &[Table<'a>],
        id: &IdentifierReference<'a>,
        name: &str,
    ) -> Option<Value<'a>>;
    /// `id`, which is no member, is no name of the file: `NaN` is the number.
    fn is_global(&mut self, id: &IdentifierReference<'a>) -> bool;
}

/// One enum: all its blocks.
#[derive(Debug)]
pub(super) struct Table<'a> {
    pub(super) name: &'a str,
    /// The start of the name in the first block.
    pub(super) declared_at: u32,
    pub(super) members: HashMap<&'a str, Value<'a>>,
    /// Step 2 lowers it.
    pub(super) later: bool,
}

/// One block of an enum.
#[derive(Debug)]
pub(super) struct Block<'a> {
    pub(super) table: usize,
    /// The enum has a block before this one in the same list.
    pub(super) merged: bool,
    /// The list is the top level of the file.
    pub(super) top: bool,
    pub(super) values: Vec<Value<'a>>,
}

/// The enums of a program, and those that the walk can see.
#[derive(Default)]
pub(super) struct Enums<'a> {
    pub(super) tables: Vec<Table<'a>>,
    /// By the start of the name of the block.
    pub(super) blocks: HashMap<u32, Block<'a>>,
    /// The tables with a name, from the outer lists to the inner ones.
    visible: HashMap<&'a str, Vec<usize>>,
    order: Vec<&'a str>,
    /// `order` at the start of each open list.
    lists: Vec<usize>,
    /// The block whose initializers the walk is in, outside of a function.
    open: Option<u32>,
}

impl<'a> Enums<'a> {
    #[inline]
    pub(super) fn active(&self) -> bool {
        !self.order.is_empty()
    }

    // ---- The lists ----

    /// The walk enters `list`, which is in a `namespace` or not. True: step 2 lowers one of its enums.
    pub(super) fn enter(
        &mut self,
        list: &ArenaVec<'a, Statement<'a>>,
        namespace: bool,
        top: bool,
        b: Build<'a>,
    ) -> bool {
        let namespaces: HashSet<&str> = list.iter().filter_map(namespace_of).collect();
        let mut here: HashMap<&'a str, usize> = HashMap::new();
        let mut any_later = false;
        self.lists.push(self.order.len());
        for it in list.iter().filter_map(enum_of) {
            let name = it.id.name.as_str();
            let at = it.id.span.start;
            let merged = here.contains_key(name);
            let table = *here.entry(name).or_insert_with(|| {
                self.tables.push(Table {
                    name,
                    declared_at: at,
                    members: HashMap::new(),
                    later: namespace || namespaces.contains(name),
                });
                self.tables.len() - 1
            });
            if !merged {
                self.visible.entry(name).or_default().push(table);
                self.order.push(name);
            }
            let mut names = ByName {
                table,
                visible: &self.visible,
                other: false,
            };
            let values = members(it, table, &mut self.tables, &mut names, b);
            let other = names.other || has_function(it, &values);
            self.tables[table].later |= other;
            any_later |= self.tables[table].later;
            let block = Block {
                table,
                merged,
                top,
                values,
            };
            self.blocks.insert(at, block);
        }
        any_later
    }

    pub(super) fn leave(&mut self) {
        let to = self.lists.pop().unwrap_or(0);
        for name in self.order.drain(to..) {
            if let Some(tables) = self.visible.get_mut(name) {
                tables.pop();
            }
        }
    }

    // ---- The walk ----

    /// The walk enters the block whose name starts at `at`. The result goes to
    /// [`Enums::close`].
    pub(super) fn open(&mut self, at: u32) -> Option<u32> {
        let later = self
            .blocks
            .get(&at)
            .is_none_or(|block| self.tables[block.table].later);
        std::mem::replace(&mut self.open, (!later).then_some(at))
    }

    /// The walk enters a function: its names can hide the members.
    #[inline]
    pub(super) fn enter_function(&mut self) -> Option<u32> {
        self.open.take()
    }

    #[inline]
    pub(super) fn close(&mut self, outer: Option<u32>) {
        self.open = outer;
    }

    /// After the walk of `it`: a member of the open enum by its name (E8), or a read `E.A`.
    #[inline(never)]
    pub(super) fn read(&self, it: &mut Expression<'a>, b: Build<'a>) {
        let own = self.open.and_then(|at| self.blocks.get(&at));
        let own = own.map(|block| block.table);
        if let Expression::Identifier(id) = it {
            let Some(own) = own else {
                return;
            };
            let table = &self.tables[own];
            let (span, name) = (id.span, id.name.as_str());
            if table.members.contains_key(name) {
                *it = b.read(span, table.name, name);
            }
            return;
        }
        let Some((id, name)) = member_read(it) else {
            return;
        };
        let Some(&table) = self.visible.get(id.name.as_str()).and_then(|t| t.last()) else {
            return;
        };
        if own == Some(table) {
            return;
        }
        let table = &self.tables[table];
        if let Some(value) = table.members.get(name)
            && let Some(constant) = value.literal(it.span(), b)
        {
            mark(it, table.declared_at, constant, b);
        }
    }

    /// `it` is no place for a constant (E5).
    #[inline]
    pub(super) fn undo_read(mut it: &mut Expression<'a>, b: Build<'a>) {
        while let Expression::ParenthesizedExpression(inner) = it {
            it = &mut inner.expression;
        }
        if let Expression::TSInstantiationExpression(_) = it {
            unmark(it, b);
        }
    }

    // ---- The lowering ----

    /// The enum in `statement`, unless step 2 lowers it.
    pub(super) fn lower(&self, statement: &mut Statement<'a>, b: Build<'a>) {
        let Some(at) = enum_of(statement).map(|it| it.id.span.start) else {
            return;
        };
        let Some(block) = self.blocks.get(&at) else {
            return;
        };
        let table = &self.tables[block.table];
        if !table.later {
            let place = match (block.merged, block.top) {
                (true, _) => Shape::Merged,
                (false, true) => Shape::Var,
                (false, false) => Shape::Let,
            };
            lower(statement, &block.values, table.name, place, b);
        }
    }
}

/// An initializer of `it` has a function or a class in it, whose names can hide the members. (The value
/// of such an initializer is no constant.)
fn has_function(it: &TSEnumDeclaration<'_>, values: &[Value<'_>]) -> bool {
    let mut functions = Functions::default();
    for (member, value) in it.body.members.iter().zip(values) {
        if let (Some(e), Value::Unknown | Value::LateText) = (&member.initializer, value) {
            functions.visit_expression(e);
        }
    }
    functions.found
}

#[derive(Default)]
struct Functions {
    depth: u32,
    found: bool,
}

impl<'a> VisitJs<'a> for Functions {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        // A tree that is too deep ends the walk of step 1.
        self.found |= self.depth > AST_CAP
            || l1::backstop(self.depth)
            || matches!(
                it,
                Expression::FunctionExpression(_)
                    | Expression::ArrowFunctionExpression(_)
                    | Expression::ClassExpression(_)
            );
        if !self.found {
            self.depth += 1;
            walk_js::walk_expression(self, it);
            self.depth -= 1;
        }
    }
}

/// The value namespace that `statement` declares.
fn namespace_of<'a>(statement: &Statement<'a>) -> Option<&'a str> {
    let name = |it: &oxc_ast::ast::TSNamespaceDeclaration<'a>| it.id.name.as_str();
    match statement {
        Statement::TSNamespaceDeclaration(it) => Some(name(it)),
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::TSNamespaceDeclaration(it) => Some(name(it)),
            _ => None,
        },
        _ => None,
    }
}

/// The names of step 1: no scope of the program is known.
struct ByName<'e, 'a> {
    table: usize,
    visible: &'e HashMap<&'a str, Vec<usize>>,
    /// An initializer reads another enum, or a name that the file can have declared.
    other: bool,
}

impl<'a> Names<'a> for ByName<'_, 'a> {
    fn member(&mut self, tables: &[Table<'a>], id: &IdentifierReference<'a>) -> Option<Value<'a>> {
        tables[self.table].members.get(id.name.as_str()).copied()
    }

    fn of_enum(
        &mut self,
        tables: &[Table<'a>],
        id: &IdentifierReference<'a>,
        name: &str,
    ) -> Option<Value<'a>> {
        let own = &tables[self.table];
        if own.members.contains_key(id.name.as_str()) {
            return None;
        }
        if id.name.as_str() == own.name {
            return own.members.get(name).copied();
        }
        let other = self.visible.get(id.name.as_str());
        self.other |= other.is_some_and(|tables| !tables.is_empty());
        None
    }

    fn is_global(&mut self, _: &IdentifierReference<'a>) -> bool {
        self.other = true;
        false
    }
}

/// The values of the members of one block, which go into the table too.
pub(super) fn members<'a>(
    it: &TSEnumDeclaration<'a>,
    table: usize,
    tables: &mut [Table<'a>],
    names: &mut impl Names<'a>,
    b: Build<'a>,
) -> Vec<Value<'a>> {
    let mut last = Value::Number(-1.0);
    let mut values = Vec::with_capacity(it.body.members.len());
    for member in &it.body.members {
        last = match &member.initializer {
            Some(e) => Fold { names, tables, b }.value(e, 0),
            None => last.next(),
        };
        if let Some(name) = member_name(&member.id) {
            tables[table].members.insert(name, last);
        }
        values.push(last);
    }
    values
}

// ---------------------------------------------------------------------------------------------
// The constants

struct Fold<'f, 'a, N> {
    names: &'f mut N,
    tables: &'f [Table<'a>],
    b: Build<'a>,
}

impl<'a, N: Names<'a>> Fold<'_, 'a, N> {
    /// The value of an initializer (E4). `depth`: of the recursion, which stops at the cap of the AST.
    fn value(&mut self, e: &Expression<'a>, depth: u32) -> Value<'a> {
        if depth > AST_CAP || l1::backstop(depth) {
            return Value::Unknown;
        }
        let depth = depth + 1;
        match e {
            Expression::NumericLiteral(n) => Value::Number(n.value),
            Expression::StringLiteral(s) => match s.value.as_str() {
                Some(text) if text.len() <= TEXT_MAX => Value::Text(text),
                _ => Value::LateText,
            },
            Expression::ParenthesizedExpression(e) => self.value(&e.expression, depth),
            Expression::TSAsExpression(e) => self.value(&e.expression, depth),
            Expression::TSSatisfiesExpression(e) => self.value(&e.expression, depth),
            Expression::TSTypeAssertion(e) => self.value(&e.expression, depth),
            Expression::TSNonNullExpression(e) => self.value(&e.expression, depth),
            Expression::Identifier(id) => match self.names.member(self.tables, id) {
                Some(value) => value,
                None => match id.name.as_str() {
                    "NaN" if self.names.is_global(id) => Value::Number(f64::NAN),
                    "Infinity" if self.names.is_global(id) => Value::Number(f64::INFINITY),
                    _ => Value::Unknown,
                },
            },
            Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_) => {
                member_read(e)
                    .and_then(|(id, name)| self.names.of_enum(self.tables, id, name))
                    .unwrap_or(Value::Unknown)
            }
            // Step 1 marked the read of another enum; `names` says if it is that enum.
            Expression::TSInstantiationExpression(t) => match marked(&t.expression) {
                Some((member, ..)) => self.value(member, depth),
                None => Value::Unknown,
            },
            Expression::TemplateLiteral(t) => {
                let mut text = Some(String::new());
                let push = |text: &mut Option<String>, part: Option<&str>| match (&mut *text, part)
                {
                    (Some(text), Some(part)) if text.len() + part.len() <= TEXT_MAX => {
                        text.push_str(part);
                    }
                    _ => *text = None,
                };
                for (i, quasi) in t.quasis.iter().enumerate() {
                    let Some(cooked) = quasi.value.cooked else {
                        return Value::Unknown;
                    };
                    push(&mut text, cooked.as_str());
                    let Some(e) = t.expressions.get(i) else {
                        continue;
                    };
                    let value = self.value(e, depth);
                    if let Value::Unknown = value {
                        return Value::Unknown;
                    }
                    push(&mut text, shown(value).as_deref());
                }
                match text {
                    Some(text) => Value::Text(self.b.text(&text)),
                    None => Value::LateText,
                }
            }
            Expression::UnaryExpression(u) => {
                let value = self.value(&u.argument, depth);
                match (u.operator, value) {
                    (UnaryOperator::UnaryPlus, Value::Number(_)) => value,
                    (UnaryOperator::UnaryNegation, Value::Number(v)) => Value::Number(-v),
                    (UnaryOperator::BitwiseNot, Value::Number(v)) => {
                        Value::Number(f64::from(!to_int32(v)))
                    }
                    _ => Value::Unknown,
                }
            }
            Expression::BinaryExpression(_) => {
                // `a + b + c + ...` has the depth of its operators, so the left side is a loop.
                let mut rights = Vec::new();
                let mut left = e;
                while let Expression::BinaryExpression(it) = left {
                    rights.push((it.operator, &it.right));
                    left = &it.left;
                }
                let mut value = self.value(left, depth);
                while let Some((operator, right)) = rights.pop() {
                    let right = self.value(right, depth);
                    value = binary(operator, value, right, self.b);
                }
                value
            }
            _ => Value::Unknown,
        }
    }
}

/// `left operator right`. As in node, only two numbers, or `+` with a string.
fn binary<'a>(
    operator: BinaryOperator,
    left: Value<'a>,
    right: Value<'a>,
    b: Build<'a>,
) -> Value<'a> {
    if let (Value::Unknown, _) | (_, Value::Unknown) = (left, right) {
        return Value::Unknown;
    }
    if left.is_text() || right.is_text() {
        if operator != BinaryOperator::Addition {
            return Value::Unknown;
        }
        return match (shown(left), shown(right)) {
            (Some(left), Some(right)) if left.len() + right.len() <= TEXT_MAX => {
                Value::Text(b.text(&format!("{left}{right}")))
            }
            _ => Value::LateText,
        };
    }
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => {
            number(operator, left, right).map_or(Value::Unknown, Value::Number)
        }
        _ => Value::Unknown,
    }
}

/// `None`: no operator of a constant.
fn number(operator: BinaryOperator, left: f64, right: f64) -> Option<f64> {
    let bits = |f: fn(i32, i32) -> i32| f64::from(f(to_int32(left), to_int32(right)));
    let count = to_int32(right) as u32 & 31;
    Some(match operator {
        BinaryOperator::Addition => left + right,
        BinaryOperator::Subtraction => left - right,
        BinaryOperator::Multiplication => left * right,
        BinaryOperator::Division => left / right,
        BinaryOperator::Remainder => ep9_math::fmod(left, right),
        BinaryOperator::Exponential => ep9_math::pow_js(left, right),
        BinaryOperator::BitwiseOR => bits(|a, b| a | b),
        BinaryOperator::BitwiseXOR => bits(|a, b| a ^ b),
        BinaryOperator::BitwiseAnd => bits(|a, b| a & b),
        BinaryOperator::ShiftLeft => f64::from(to_int32(left) << count),
        BinaryOperator::ShiftRight => f64::from(to_int32(left) >> count),
        BinaryOperator::ShiftRightZeroFill => f64::from(to_int32(left) as u32 >> count),
        _ => return None,
    })
}

/// ToString of a constant. `None`: the program makes it.
fn shown(value: Value<'_>) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.to_owned()),
        Value::Number(v) => Some(number_text(v)),
        _ => None,
    }
}

/// Number::toString(v) (ECMA-262 §6.1.6.1.20), with the digits that the VM takes too.
fn number_text(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v == 0.0 {
        return "0".to_owned();
    }
    let sign = if v < 0.0 { "-" } else { "" };
    if v.is_infinite() {
        return format!("{sign}Infinity");
    }
    // Step 5: v = digits * 10^(n - k), with k digits.
    let (digits, exponent) = ep9_math::shortest_decimal(v.abs());
    let digits = digits.to_string();
    let k = digits.len() as i32;
    let n = exponent + k;
    let zeros = |count: i32| "0".repeat(count as usize);
    match n {
        _ if k <= n && n <= 21 => format!("{sign}{digits}{}", zeros(n - k)),
        1..=21 => {
            let (whole, part) = digits.split_at(n as usize);
            format!("{sign}{whole}.{part}")
        }
        -5..=0 => format!("{sign}0.{}{digits}", zeros(-n)),
        _ => {
            let (first, rest) = digits.split_at(1);
            let point = if rest.is_empty() { "" } else { "." };
            let plus = if n > 0 { "+" } else { "-" };
            format!("{sign}{first}{point}{rest}e{plus}{}", (n - 1).abs())
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The reads

/// `it` is `id.name` or `id["name"]`.
pub(super) fn member_read<'e, 'a>(
    it: &'e Expression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'a str)> {
    let (object, name) = match it {
        Expression::StaticMemberExpression(m) if !m.optional => {
            (&m.object, m.property.name.as_str())
        }
        Expression::ComputedMemberExpression(m) if !m.optional => {
            let name = match &m.expression {
                Expression::StringLiteral(s) => s.value.as_str()?,
                Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                    t.quasis.first()?.value.cooked?.as_str()?
                }
                _ => return None,
            };
            (&m.object, name)
        }
        _ => return None,
    };
    match object {
        Expression::Identifier(id) => Some((id, name)),
        _ => None,
    }
}

/// The marker of a read (E5, E6): `f<>` around the sequence `member, constant`, whose span is the
/// name of the enum. No text gives such a node after step 1.
fn mark<'a>(it: &mut Expression<'a>, declared_at: u32, constant: Expression<'a>, b: Build<'a>) {
    let ast = b.ast();
    let span = it.span();
    let member = it.take_in(&b.arena);
    let at = Span::new(declared_at, declared_at);
    let both = Expression::new_sequence_expression(at, b.vec([member, constant]), &ast);
    let none = TSTypeParameterInstantiation::boxed(at, ArenaVec::new_in(&ast), &ast);
    *it = Expression::new_ts_instantiation_expression(span, both, none, &ast);
}

fn unmark<'a>(it: &mut Expression<'a>, b: Build<'a>) {
    if let Expression::TSInstantiationExpression(t) = it
        && let Expression::SequenceExpression(both) = &mut t.expression
        && let Some(member) = both.expressions.first_mut()
    {
        *it = member.take_in(&b.arena);
    }
}

/// The member, the constant and the start of the name of the enum of a marked read.
pub(super) fn marked<'e, 'a>(
    it: &'e Expression<'a>,
) -> Option<(&'e Expression<'a>, &'e Expression<'a>, u32)> {
    match it {
        Expression::SequenceExpression(both) => match both.expressions.as_slice() {
            [member, constant] => Some((member, constant, both.span.start)),
            _ => None,
        },
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// The scope function

/// Where the object of an enum lives.
#[derive(Clone, Copy)]
pub(super) enum Shape<'a> {
    /// `var E = function (E) { .. return E }(E || {})`.
    Var,
    /// `let E = function (E) { .. return E }({})`.
    Let,
    /// `(function (E) { .. })(E)`.
    Merged,
    /// `(function (E) { .. })(N.E || (N.E = {}))`: an export of the namespace `N`.
    Member(&'a str),
}

/// `statement` declares an enum: its lowered form. `param` is the name of the parameter.
pub(super) fn lower<'a>(
    statement: &mut Statement<'a>,
    values: &[Value<'a>],
    param: &'a str,
    shape: Shape<'a>,
    b: Build<'a>,
) {
    let (export, declaration) = match statement {
        Statement::TSEnumDeclaration(it) => (None, it.take_in(&b.arena)),
        Statement::ExportDeclaration(export) => match &mut export.declaration {
            Declaration::TSEnumDeclaration(it) => {
                let it = it.take_in(&b.arena);
                (Some(export.take_in_box(&b.arena)), it)
            }
            _ => return,
        },
        _ => return,
    };
    let mut it = declaration;
    let ast = b.ast();
    let (span, name) = (it.span, it.id.name.as_str());
    let argument = match shape {
        Shape::Var => {
            let empty = Expression::new_object_expression(it.id.span, ArenaVec::new_in(&ast), &ast);
            let own = b.ident(it.id.span, name);
            let or = oxc_ast::ast::LogicalOperator::Or;
            Expression::new_logical_expression(it.id.span, own, or, empty, &ast)
        }
        Shape::Let => Expression::new_object_expression(it.id.span, ArenaVec::new_in(&ast), &ast),
        Shape::Merged => b.ident(it.id.span, name),
        Shape::Member(holder) => b.or_new_object(it.id.span, Some(holder), name),
    };
    let mut body = member_statements(&mut it, values, param, b);
    let declares = matches!(shape, Shape::Var | Shape::Let);
    if declares {
        let end = after(span);
        let result = Some(b.ident(end, param));
        body.push(Statement::new_return_statement(end, result, &ast));
    }
    let parts = ScopeCall {
        span,
        id: it.id.span,
        param,
    };
    let call = b.scope_call(parts, ArenaVec::new_in(&ast), body, argument);
    if !declares {
        *statement = b.statement(span, call);
        return;
    }
    let kind = match shape {
        Shape::Var => VariableDeclarationKind::Var,
        _ => VariableDeclarationKind::Let,
    };
    let declaration = b.declaration(span, kind, it.id, Some(call));
    *statement = match export {
        Some(mut export) => {
            export.declaration = Declaration::VariableDeclaration(declaration);
            Statement::ExportDeclaration(export)
        }
        None => Statement::VariableDeclaration(declaration),
    };
}

/// `E[E.A = 0] = "A"` for each member.
fn member_statements<'a>(
    it: &mut TSEnumDeclaration<'a>,
    values: &[Value<'a>],
    param: &'a str,
    b: Build<'a>,
) -> ArenaVec<'a, Statement<'a>> {
    let ast = b.ast();
    let members = it.body.members.iter_mut();
    let inits: Vec<_> = members.map(|member| member.initializer.take()).collect();
    let mut body = ArenaVec::with_capacity_in(inits.len() + 1, &ast);
    for ((member, init), &value) in it.body.members.iter().zip(inits).zip(values) {
        let at = member.id.span();
        let expression = match (
            value.literal(init.as_ref().map_or(at, GetSpan::span), b),
            init,
        ) {
            (Some(constant), _) => constant,
            (None, Some(init)) => init,
            (None, None) => Expression::new_void_0(at, &ast),
        };
        let target = match member_of(at, param, &member.id, b) {
            Expression::StaticMemberExpression(m) => AssignmentTarget::StaticMemberExpression(m),
            Expression::ComputedMemberExpression(m) => {
                AssignmentTarget::ComputedMemberExpression(m)
            }
            _ => continue,
        };
        let mut store = b.assign(member.span, target, expression);
        if !value.is_text() {
            let object = b.ident(at, param);
            let target = ComputedMemberExpression::boxed(member.span, object, store, false, &ast);
            let target = AssignmentTarget::ComputedMemberExpression(target);
            store = b.assign(member.span, target, name_literal(at, &member.id, b));
        }
        body.push(b.statement(member.span, store));
    }
    body
}

/// `param.name`. A name that starts with a digit can be an index, so it stands in brackets.
fn member_of<'a>(
    span: Span,
    param: &'a str,
    name: &TSEnumMemberName<'a>,
    b: Build<'a>,
) -> Expression<'a> {
    match member_name(name) {
        Some(text) if !text.starts_with(|c: char| c.is_ascii_digit()) => b.read(span, param, text),
        _ => {
            let (object, key) = (b.ident(span, param), name_literal(span, name, b));
            Expression::new_computed_member_expression(span, object, key, false, &b.ast())
        }
    }
}

/// The name of a member. `None`: it has a lone surrogate.
pub(super) fn member_name<'a>(id: &TSEnumMemberName<'a>) -> Option<&'a str> {
    match id {
        TSEnumMemberName::Identifier(it) => Some(it.name.as_str()),
        TSEnumMemberName::String(it) | TSEnumMemberName::ComputedString(it) => it.value.as_str(),
        TSEnumMemberName::ComputedTemplateString(it) => it.quasis.first()?.value.cooked?.as_str(),
    }
}

/// The name of a member as a string literal.
fn name_literal<'a>(span: Span, id: &TSEnumMemberName<'a>, b: Build<'a>) -> Expression<'a> {
    let ast = b.ast();
    match id {
        TSEnumMemberName::Identifier(it) => {
            Expression::new_string_literal(span, it.name.as_str(), None, &ast)
        }
        TSEnumMemberName::String(it) | TSEnumMemberName::ComputedString(it) => {
            Expression::new_string_literal(span, it.value, None, &ast)
        }
        TSEnumMemberName::ComputedTemplateString(it) => {
            match it.quasis.first().and_then(|quasi| quasi.value.cooked) {
                Some(text) => Expression::new_string_literal(span, text, None, &ast),
                None => Expression::new_string_literal(span, "", None, &ast),
            }
        }
    }
}
