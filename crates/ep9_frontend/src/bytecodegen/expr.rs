//! Expressions. Every `expr` leaves the value in the accumulator (G4).
//!
//! # Tests and operands that need fewer instructions
//!
//! ```text
//! if (a != b)      TestEqual a; JumpIfTrue else          (no LogicalNot)
//! if (a == null)   Ldar a; JumpIfUndefinedOrNull L; Jump else; L:
//! if (a != null)   Ldar a; JumpIfUndefinedOrNull else
//! if (a === null)  Ldar a; JumpIfNotNull else            (undefined: JumpIfNotUndefined)
//! a && b();        <a>; JumpIfToBooleanFalse end; <b()>  (`a` as a test: no value is needed)
//! 0 < a, 2 * a     as `a > 0` and `a * 2`                (the literal takes no register)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | X1 | A test of `==`, `!=`, `===` or `!==` jumps on the answer of the compare, and `!=` and `!==` turn the jump around | `LogicalNot` is a dispatch that only turns the answer around |
//! | X2 | In a test, a compare with `null`, `undefined` or `void 0` is a jump on the value itself, and so is `typeof x == "undefined"` ([`FnGen::nil`]) | `x == null` is "null or undefined" for each value: ep9 has no object with `[[IsHTMLDDA]]`. The compare runs no code of `x` |
//! | X3 | The name `undefined` that no scope of the unit binds is the value itself ([`FnGen::load_ref`]) | The property of the global object is not writable and not configurable, and a script cannot declare a global lexical `undefined` (ECMA-262 GlobalDeclarationInstantiation step 3.c). V8 does the same |
//! | X4 | A literal on the left of a compare or of `*`, `&`, `\|`, `^` goes to the right, with the compare turned around. Not `+`: it joins strings in order. Not when the other operand would become the first instruction of a statement and can throw there ([`FnGen::literal_moves`]) | A literal runs no code, so the order of the steps is the same. The first instruction of a statement has the position of the statement, so a load that throws would report another place |
//! | X5 | `&`, `\|` and `^` with a number literal that is no int32 take its ToInt32 (`x & 0xffffffff` is `x & -1`) | The operator does the same, and a BigInt `x` is a TypeError in both forms |
//! | X6 | A part of a statement whose value nobody reads leaves none ([`FnGen::expr_unused`]). It keeps the value if an error in it would have another position without | The place of an error does not depend on the form |
//! | X7 | `!0`, `!1` and `!` of another literal are `true` or `false`, as a value, in a test, as an operand and in a boilerplate. `!!x` is one `ToBoolean`, and `!!(a < b)` is the compare ([`literal_truth`], [`FnGen::truth_value`]) | Minified code writes `true` as `!0` and a conversion as `!!x`. ToBoolean runs no code. V8 does the same |
//! | X8 | A jump on a value that is always a boolean (a compare, `!x`, `in`, `instanceof`, `delete`, and `&&` and `\|\|` of them) is a `JumpIfTrue` or a `JumpIfFalse`: `a !== b && c` as a value ([`FnGen::jump_on_truth`]) | It asks nothing about the value, and T0 runs it with the test before it (`interp::dsl::branch_ahead`) |

use ep9_bytecode::{
    ConstIndex, FeedbackSlotKind, Label, Oddball, Register, RegisterList, RuntimeId, TypeOfLiteral,
    UnitString,
};
use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, AssignmentExpression, AssignmentOperator,
    AssignmentTarget, BinaryExpression, BinaryOperator, CallExpression, ChainElement,
    ChainExpression, ComputedMemberExpression, ConditionalExpression, Expression,
    LogicalExpression, LogicalOperator, MemberExpression, NewExpression, ObjectExpression,
    ObjectMethodKind, ObjectMethodProperty, ObjectProperty, ObjectPropertyKind, PropertyKey,
    SequenceExpression, SimpleAssignmentTarget, StaticMemberExpression, StringLiteral,
    TaggedTemplateExpression, TemplateLiteral, UnaryExpression, UnaryOperator, UpdateExpression,
    UpdateOperator,
};
use oxc_ast::match_expression;
use oxc_span::{GetSpan, Span};

use super::func::{FnGen, Gen};
use super::key_once;
use super::literal::{self, Name, SeenKeys};
use super::lookup::runs_no_code;
use crate::scope::{BindingLocation, FrameSlot, ImplicitRef, NameId, Reference, Resolution};

/// A binary operator with a register form and a Smi form.
#[derive(Clone, Copy)]
enum Arith {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Sar,
    Shr,
}

impl Arith {
    /// ToInt32 of both operands, in any order.
    fn is_bitwise(self) -> bool {
        matches!(self, Arith::BitOr | Arith::BitXor | Arith::BitAnd)
    }

    /// `a OP b` is `b OP a`, for a number literal `a`.
    fn commutes(self) -> bool {
        self.is_bitwise() || matches!(self, Arith::Mul)
    }
}

/// The position of a leaf of a test, for an instruction with no position of its own.
#[derive(Clone, Copy)]
enum Leaf {
    /// `if ((x = 1))`: the start of `x = 1`.
    Test,
    /// The left side of `(x = 1) && y`: the start with the parentheses, as for a value.
    Value,
}

/// `null` or `undefined`, as an operand of an equality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nil {
    Null,
    Undefined,
}

/// The compare `b OP' a` that is `a OP b`.
fn turned(op: BinaryOperator) -> BinaryOperator {
    match op {
        BinaryOperator::LessThan => BinaryOperator::GreaterThan,
        BinaryOperator::LessEqualThan => BinaryOperator::GreaterEqualThan,
        BinaryOperator::GreaterThan => BinaryOperator::LessThan,
        BinaryOperator::GreaterEqualThan => BinaryOperator::LessEqualThan,
        // The equalities are the same from both sides.
        op => op,
    }
}

fn arith_of(op: BinaryOperator) -> Option<Arith> {
    Some(match op {
        BinaryOperator::Addition => Arith::Add,
        BinaryOperator::Subtraction => Arith::Sub,
        BinaryOperator::Multiplication => Arith::Mul,
        BinaryOperator::Division => Arith::Div,
        BinaryOperator::Remainder => Arith::Mod,
        BinaryOperator::Exponential => Arith::Exp,
        BinaryOperator::BitwiseOR => Arith::BitOr,
        BinaryOperator::BitwiseXOR => Arith::BitXor,
        BinaryOperator::BitwiseAnd => Arith::BitAnd,
        BinaryOperator::ShiftLeft => Arith::Shl,
        BinaryOperator::ShiftRight => Arith::Sar,
        BinaryOperator::ShiftRightZeroFill => Arith::Shr,
        _ => return None,
    })
}

/// The target of a member expression whose object (and key) are already evaluated.
#[derive(Clone, Copy)]
pub(crate) enum MemberRef {
    Named {
        obj: Register,
        name: ConstIndex,
    },
    Keyed {
        obj: Register,
        key: Register,
    },
    /// `pin`: [scratch, base], the base that [`FnGen::pin_super_base`] read at the reference,
    /// for a GetValue or PutValue that comes after other code; `None` if nothing runs between.
    SuperNamed {
        this: Register,
        home: Register,
        name: ConstIndex,
        pin: Option<RegisterList>,
    },
    SuperKeyed {
        this: Register,
        home: Register,
        key: Register,
        pin: Option<RegisterList>,
    },
    /// `o.#m` or `o.#a`, a private method or accessor (private.rs): `brand` holds the class
    /// brand, `get` the method or the getter, `set` the setter (`None` for a method). `name` is
    /// the private name (`#m`, for the TypeError text of a store to a method). `at` is the
    /// `#name` offset.
    PrivateBranded {
        obj: Register,
        brand: Register,
        get: Register,
        set: Option<Register>,
        name: NameId,
        at: u32,
    },
}

/// An assignment target with its reference parts evaluated.
pub(crate) enum Prepared<'a, 's> {
    Binding(&'s Reference),
    /// A dynamic name resolved before the right-hand side (`lookup.rs`
    /// `resolve_dynamic`): `regs` = [environment, name, value, strict].
    Dynamic {
        r: &'s Reference,
        regs: RegisterList,
    },
    /// A name that no scope declares, in strict code, resolved before the right-hand side
    /// (`lookup.rs` `resolve_unresolvable`): `regs` as for `Dynamic`.
    GlobalResolved {
        r: &'s Reference,
        regs: RegisterList,
    },
    Member(MemberRef),
    Pattern(&'a oxc_ast::ast::AssignmentTargetPattern<'a>),
}

/// The expression is a direct `eval(...)` call (same rule as the scope pass).
pub(crate) fn is_direct_eval(call: &CallExpression<'_>) -> bool {
    if call.optional {
        return false;
    }
    let mut callee = &call.callee;
    while let Expression::ParenthesizedExpression(p) = callee {
        callee = &p.expression;
    }
    matches!(callee, Expression::Identifier(id) if id.name == "eval")
}

/// The expression cannot write a register local: literals, identifiers, `this`.
fn write_free(e: &Expression<'_>) -> bool {
    match e {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::Identifier(_)
        | Expression::ThisExpression(_) => true,
        Expression::ParenthesizedExpression(p) => write_free(&p.expression),
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        _ => literal_truth(e).is_some(),
    }
}

/// ToBoolean of `e`, if `e` is a literal or a literal behind up to 3 `!` (X7): `!0` and `!1` are
/// `true` and `false` in minified code.
fn literal_truth(mut e: &Expression<'_>) -> Option<bool> {
    let mut not = false;
    // The bound: a chain of `!` is walked once for each of its members.
    for _ in 0..=3 {
        let truth = match e.without_parentheses() {
            Expression::BooleanLiteral(b) => b.value,
            Expression::NumericLiteral(n) => n.value != 0.0 && !n.value.is_nan(),
            Expression::StringLiteral(s) => !s.value.is_empty(),
            Expression::NullLiteral(_) => false,
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                not = !not;
                e = &u.argument;
                continue;
            }
            _ => return None,
        };
        return Some(truth != not);
    }
    None
}

/// `true`, `false`, or one behind `!`: a test of it that does not jump writes no instruction, and the
/// next one has the position of the statement (`true ? x : y`).
fn boolean_literal(mut e: &Expression<'_>) -> bool {
    loop {
        match e.without_parentheses() {
            Expression::BooleanLiteral(_) => return true,
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                e = &u.argument;
            }
            _ => return false,
        }
    }
}

/// The value of `e` is always `true` or `false` (X7, X8). It looks into `&&`, `||` and `??` down to 3
/// of them, so a long chain does not cost more for each of its members.
fn always_boolean(e: &Expression<'_>) -> bool {
    boolean_within(e, 3)
}

fn boolean_within(e: &Expression<'_>, depth: u32) -> bool {
    match e.without_parentheses() {
        Expression::BooleanLiteral(_) | Expression::PrivateInExpression(_) => true,
        Expression::UnaryExpression(u) => {
            matches!(
                u.operator,
                UnaryOperator::LogicalNot | UnaryOperator::Delete
            )
        }
        Expression::BinaryExpression(b) => {
            b.operator.is_equality()
                || b.operator.is_compare()
                || matches!(b.operator, BinaryOperator::In | BinaryOperator::Instanceof)
        }
        Expression::LogicalExpression(l) => {
            depth > 0 && boolean_within(&l.left, depth - 1) && boolean_within(&l.right, depth - 1)
        }
        _ => false,
    }
}

/// The value of a number literal, also with a minus in front.
fn number_literal(e: &Expression<'_>) -> Option<f64> {
    match e.without_parentheses() {
        Expression::NumericLiteral(n) => Some(n.value),
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => {
            match &u.argument {
                Expression::NumericLiteral(n) => Some(-n.value),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The literal `e` as the operand of the Smi form of `op`: an int32 (not -0), or for a bit
/// operator the ToInt32 of an integer (X5). A shift and `**` take only a literal without a minus.
fn smi_operand(op: Arith, e: &Expression<'_>) -> Option<i32> {
    /// The integers that `f64` and `i64` both hold exactly.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    let v = number_literal(e)?;
    if op.is_bitwise() {
        // The low 32 bits.
        return (v.fract() == 0.0 && v.abs() <= EXACT).then_some(v as i64 as i32);
    }
    let any = matches!(
        op,
        Arith::Add | Arith::Sub | Arith::Mul | Arith::Div | Arith::Mod
    );
    literal::as_smi(v).filter(|&i| any || i >= 0)
}

/// A literal whose load runs no code, for an operand that changes its place (X4).
fn plain_literal(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::StringLiteral(_) => true,
        Expression::UnaryExpression(u) => {
            matches!(
                u.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::Void
            ) && matches!(&u.argument, Expression::NumericLiteral(_))
                || literal_truth(e).is_some()
        }
        _ => false,
    }
}

impl<'a, 's> FnGen<'a, 's> {
    pub(crate) fn expr(&mut self, e: &'a Expression<'a>) -> Gen {
        self.enter(e.span())?;
        let result = self.expr_inner(e, None);
        self.leave();
        result
    }

    /// NamedEvaluation: an anonymous function or class gets `name`.
    pub(crate) fn named_value(&mut self, e: &'a Expression<'a>, name: Option<Name<'a>>) -> Gen {
        self.enter(e.span())?;
        let result = self.expr_inner(e, name);
        self.leave();
        result
    }

    /// NamedEvaluation of `e` under a computed key: the name is the property key in `key`
    /// (already ToPropertyKey'd). An anonymous class gets it inside ClassDefinitionEvaluation,
    /// before its static elements run, and the result is false. Any other `e` is evaluated
    /// without a name, and the result says whether it is an anonymous function definition:
    /// the caller then names it at the define (flag bit 0), since a function cannot observe
    /// its name before that.
    pub(crate) fn keyed_named_value(&mut self, e: &'a Expression<'a>, key: Register) -> Gen<bool> {
        if let Expression::ClassExpression(c) = e.without_parentheses()
            && c.id.is_none()
        {
            self.enter(e.span())?;
            let result = self.class(c, None, Some(key));
            self.leave();
            result?;
            return Ok(false);
        }
        let anonymous = e.is_anonymous_function_definition();
        self.named_value(e, None)?;
        Ok(anonymous)
    }

    /// Evaluate for side effects only.
    pub(crate) fn expr_effect(&mut self, e: &'a Expression<'a>) -> Gen {
        match e {
            Expression::AssignmentExpression(a) => {
                self.enter(e.span())?;
                let r = self.assignment(a, false);
                self.leave();
                r
            }
            Expression::UpdateExpression(u) => {
                self.enter(e.span())?;
                let r = self.update(u, false);
                self.leave();
                r
            }
            Expression::SequenceExpression(s) => {
                self.enter(e.span())?;
                let r = s.expressions.iter().try_for_each(|x| self.expr_effect(x));
                self.leave();
                r
            }
            Expression::ParenthesizedExpression(p) => self.expr_effect(&p.expression),
            _ => self.expr_unused(e),
        }
    }

    /// [`Self::expr`] with no use of the value, for a part of a statement. An error in it has the
    /// position that it has in `expr`, so the forms that report another place keep the value:
    ///
    /// ```text
    /// a && (g = 1);    the store to a global reports `(`; with no value it reports `g`
    /// a && ++g;        the same: `++`, not `g`
    /// a && (x++);      ToNumeric reports `(`; with no value `Inc` reports `x`
    /// ```
    fn expr_unused(&mut self, e: &'a Expression<'a>) -> Gen {
        self.enter(e.span())?;
        let r = match e.without_parentheses() {
            Expression::AssignmentExpression(a) => {
                let keep = a
                    .left
                    .as_simple_assignment_target()
                    .is_some_and(|t| self.is_global_target(t));
                self.assignment(a, keep)
            }
            Expression::UpdateExpression(u) => {
                let keep = if u.prefix {
                    self.is_global_target(&u.argument)
                } else {
                    matches!(e, Expression::ParenthesizedExpression(_))
                };
                self.update(u, keep)
            }
            Expression::LogicalExpression(l) => self.logical_effect(l),
            Expression::ConditionalExpression(c) => self.conditional(c, false),
            Expression::SequenceExpression(s) => self.sequence(s, false),
            _ => self.expr_inner(e, None),
        };
        self.leave();
        r
    }

    /// `t` is a name of a global, or a name that the VM looks up.
    fn is_global_target(&self, t: &SimpleAssignmentTarget<'_>) -> bool {
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = t else {
            return false;
        };
        let r = id.reference_id.get().and_then(|r| self.sa.reference(r));
        !r.is_some_and(|r| {
            matches!(r.resolution, Resolution::Binding { binding, .. }
            if !matches!(
                self.binding(binding).location,
                BindingLocation::Global | BindingLocation::GlobalLexical
            ))
        })
    }

    fn sequence(&mut self, s: &'a SequenceExpression<'a>, value: bool) -> Gen {
        let (last, rest) = s.expressions.split_last().expect("non-empty sequence");
        rest.iter().try_for_each(|x| self.expr_effect(x))?;
        self.value_or_effect(last, value)
    }

    /// `a && b`, `a || b` or `a ?? b` with no use of the value: `a` is a test.
    fn logical_effect(&mut self, l: &'a LogicalExpression<'a>) -> Gen {
        let end = self.b.new_label();
        match l.operator {
            LogicalOperator::And => self.test(&l.left, end, false, Leaf::Value)?,
            LogicalOperator::Or => self.test(&l.left, end, true, Leaf::Value)?,
            LogicalOperator::Coalesce => {
                self.expr(&l.left)?;
                self.jump_if_not_nullish(end);
            }
        }
        self.keep_statement_start();
        self.expr_unused(&l.right)?;
        self.b.bind(end);
        Ok(())
    }

    /// Evaluate into a new temporary.
    pub(crate) fn expr_to_temp(&mut self, e: &'a Expression<'a>) -> Gen<Register> {
        let r = self.temp();
        self.expr(e)?;
        self.b.star(r);
        Ok(r)
    }

    /// Evaluate into `r`.
    pub(crate) fn expr_into(&mut self, e: &'a Expression<'a>, r: Register) -> Gen {
        self.expr(e)?;
        self.b.star(r);
        Ok(())
    }

    /// A plain local (register or parameter, no hole check) that `e` reads.
    fn local_register(&self, e: &Expression<'_>) -> Option<Register> {
        let Expression::Identifier(id) = e.without_parentheses() else {
            return None;
        };
        let r = self.sa.reference(id.reference_id.get()?)?;
        let Resolution::Binding {
            binding,
            hole_check,
            ..
        } = r.resolution
        else {
            return None;
        };
        if hole_check && !self.b.known(binding.0) {
            return None;
        }
        match self.binding(binding).location {
            BindingLocation::Register(i) => Some(Register::local(i)),
            BindingLocation::Parameter(i) => Some(Register::parameter(i)),
            _ => None,
        }
    }

    /// `e` as a register operand. A plain local is used directly when `later` cannot write it
    /// (G4); else a new temporary.
    fn operand_reg(&mut self, e: &'a Expression<'a>, later: &Expression<'_>) -> Gen<Register> {
        if write_free(later)
            && let Some(r) = self.local_register(e)
        {
            return Ok(r);
        }
        self.expr_to_temp(e)
    }

    fn expr_inner(&mut self, e: &'a Expression<'a>, name: Option<Name<'a>>) -> Gen {
        match e {
            Expression::BooleanLiteral(b) => {
                if b.value {
                    self.b.lda_true();
                } else {
                    self.b.lda_false();
                }
                Ok(())
            }
            Expression::NullLiteral(_) => {
                self.b.lda_null();
                Ok(())
            }
            Expression::NumericLiteral(n) => {
                self.number(n.value);
                Ok(())
            }
            Expression::BigIntLiteral(n) => {
                let k = self
                    .b
                    .bigint_constant(literal::bigint_from_decimal(n.value.as_str()));
                self.b.lda_constant(k);
                Ok(())
            }
            Expression::RegExpLiteral(r) => {
                let k = self.str_const(r.regex.pattern.text.as_str());
                let s = self.slot(FeedbackSlotKind::Literal);
                self.expr_pos(r.span.start);
                self.b
                    .create_reg_exp_literal(k, s, literal::regexp_flags(r.regex.flags));
                Ok(())
            }
            Expression::StringLiteral(s) => {
                let k = self.string_literal(s);
                self.b.lda_constant(k);
                Ok(())
            }
            Expression::TemplateLiteral(t) => self.template(t),
            Expression::Identifier(id) => {
                let r = self.reference_of(id)?;
                self.load_ref(r, false);
                Ok(())
            }
            Expression::Super(s) => self.unsupported("bare super", s.span),
            Expression::ArrayExpression(a) => self.array(a),
            Expression::ArrowFunctionExpression(f) => {
                if f.r#async {
                    self.async_closure(f.span)?;
                }
                let id = self.function_id(f.span)?;
                self.jobs.push(super::Job::Arrow { node: f, id, name });
                self.create_closure(id);
                Ok(())
            }
            Expression::AssignmentExpression(a) => self.assignment(a, true),
            Expression::AwaitExpression(a) => self.await_expr(a),
            Expression::BinaryExpression(b) => self.binary(b),
            Expression::CallExpression(c) => self.call(c),
            Expression::ChainExpression(c) => self.chain(c),
            Expression::ClassExpression(c) => {
                let name =
                    c.id.as_ref()
                        .map(|id| Name::Text(id.name.as_str()))
                        .or(name);
                self.class(c, name, None)
            }
            Expression::ConditionalExpression(c) => self.conditional(c, true),
            Expression::FunctionExpression(f) => {
                let name =
                    f.id.as_ref()
                        .map(|id| Name::Text(id.name.as_str()))
                        .or(name);
                let id = self.closure(f, name)?;
                self.create_closure(id);
                Ok(())
            }
            Expression::ImportExpression(i) => self.import_call(i),
            Expression::LogicalExpression(l) => self.logical(l),
            Expression::NewExpression(n) => self.new_expr(n),
            Expression::ObjectExpression(o) => self.object(o),
            Expression::ParenthesizedExpression(p) => self.expr_inner(&p.expression, name),
            Expression::SequenceExpression(s) => self.sequence(s, true),
            Expression::TaggedTemplateExpression(t) => self.tagged_template(t),
            Expression::ThisExpression(t) => {
                let r = self.implicit(t.span.start, ImplicitRef::This)?;
                self.load_ref(r, false);
                Ok(())
            }
            Expression::UnaryExpression(u) => self.unary(u),
            Expression::UpdateExpression(u) => self.update(u, true),
            Expression::YieldExpression(y) => self.yield_expr(y),
            Expression::PrivateInExpression(p) => self.private_in(p),
            Expression::ImportMeta(m) => self.import_meta(m),
            Expression::NewTarget(t) => {
                let r = self.implicit(t.span.start, ImplicitRef::NewTarget)?;
                self.load_ref(r, false);
                Ok(())
            }
            Expression::JSXElement(j) => self.unsupported("JSX", j.span),
            Expression::JSXFragment(j) => self.unsupported("JSX", j.span),
            Expression::TSAsExpression(t) => self.expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.expr(&t.expression),
            Expression::TSTypeAssertion(t) => self.expr(&t.expression),
            Expression::TSNonNullExpression(t) => self.expr(&t.expression),
            Expression::TSInstantiationExpression(t) => self.marker(t),
            Expression::V8IntrinsicExpression(v) => self.unsupported("V8 intrinsics", v.span),
            Expression::StaticMemberExpression(m) => self.static_member(m),
            Expression::ComputedMemberExpression(m) => self.computed_member(m),
            Expression::PrivateFieldExpression(p) => self.private_get(p),
        }
    }

    // ---- Literals ----

    /// `acc = v` for a small integer.
    pub(crate) fn smi(&mut self, v: i32) {
        if v == 0 {
            self.b.lda_zero();
        } else {
            self.b.lda_smi(v);
        }
    }

    pub(crate) fn number(&mut self, v: f64) {
        match literal::as_smi(v) {
            Some(0) => {
                self.b.lda_zero();
            }
            Some(i) => {
                self.b.lda_smi(i);
            }
            None => {
                let k = self.b.number_constant(v);
                self.b.lda_constant(k);
            }
        }
    }

    fn string_literal(&mut self, s: &StringLiteral<'_>) -> ConstIndex {
        let id = literal::js_text_id(&mut self.b, s.value.as_str(), s.value.encode_utf16());
        self.b.id_constant(id)
    }

    fn template(&mut self, t: &'a TemplateLiteral<'a>) -> Gen {
        // `None`: no text.
        let cooked = |g: &mut Self, i: usize| {
            let c = t.quasis[i].value.cooked?;
            let id = literal::js_text_id(&mut g.b, c.as_str(), c.encode_utf16());
            (!g.b.text(id).is_empty()).then_some(id)
        };
        if t.expressions.is_empty() {
            let k = match cooked(self, 0) {
                Some(id) => self.b.id_constant(id),
                None => self.str_const(""),
            };
            self.b.lda_constant(k);
            return Ok(());
        }
        let m = self.mark();
        let acc = self.temp();
        let mut have = false;
        if let Some(first) = cooked(self, 0) {
            let k = self.b.id_constant(first);
            self.b.lda_constant(k).star(acc);
            have = true;
        }
        for (i, e) in t.expressions.iter().enumerate() {
            self.expr(e)?;
            self.expr_pos(e.span().start);
            self.b.to_string();
            if have {
                let s = self.slot(FeedbackSlotKind::BinaryOp);
                self.b.add(acc, s);
            }
            have = true;
            if let Some(q) = cooked(self, i + 1) {
                self.b.star(acc);
                let k = self.b.id_constant(q);
                let s = self.slot(FeedbackSlotKind::BinaryOp);
                self.b.lda_constant(k).add(acc, s);
            }
            if i + 1 < t.expressions.len() {
                self.b.star(acc);
            }
        }
        self.release(m);
        Ok(())
    }

    fn tagged_template(&mut self, t: &'a TaggedTemplateExpression<'a>) -> Gen {
        let mut parts = Vec::with_capacity_in(t.quasi.quasis.len(), self.cx.arena);
        for q in &t.quasi.quasis {
            parts.push((
                UnitString::new(&literal::template_raw(q.value.raw.as_str())),
                literal::template_cooked(&q.value),
            ));
        }
        let m = self.mark();
        let callee = self.temp();
        let n = 1 + t.quasi.expressions.len() as u32;
        let receiver = self.callee_and_receiver(&t.tag, callee, n)?;
        let args = match receiver {
            Some(list) => list,
            None => self.temps(n),
        };
        let first = if receiver.is_some() { 1 } else { 0 };
        let k = self.b.template_object(parts);
        let s = self.slot(FeedbackSlotKind::Literal);
        self.b.get_template_object(k, s).star(args.get(first));
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            self.expr_into(e, args.get(first + 1 + i as u32))?;
        }
        self.expr_pos(t.span.start);
        self.emit_call(callee, args, receiver.is_some(), false);
        self.release(m);
        Ok(())
    }

    /// The constant for a boilerplate element or property value, if `e` is a constant.
    fn boilerplate_value(&mut self, e: &'a Expression<'a>, depth: u32) -> Option<ConstIndex> {
        match e {
            Expression::NumericLiteral(n) => Some(self.b.number_constant(n.value)),
            Expression::StringLiteral(s) => Some(self.string_literal(s)),
            Expression::BooleanLiteral(b) => Some(self.b.oddball_constant(if b.value {
                Oddball::True
            } else {
                Oddball::False
            })),
            Expression::NullLiteral(_) => Some(self.b.oddball_constant(Oddball::Null)),
            Expression::BigIntLiteral(n) => Some(
                self.b
                    .bigint_constant(literal::bigint_from_decimal(n.value.as_str())),
            ),
            Expression::UnaryExpression(u)
                if u.operator == UnaryOperator::UnaryNegation
                    && matches!(u.argument, Expression::NumericLiteral(_)) =>
            {
                let Expression::NumericLiteral(n) = &u.argument else {
                    unreachable!()
                };
                Some(self.b.number_constant(-n.value))
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                let truth = literal_truth(e)?;
                Some(
                    self.b
                        .oddball_constant(if truth { Oddball::True } else { Oddball::False }),
                )
            }
            Expression::ArrayExpression(a) if depth < 4 => {
                let mut elems = Vec::with_capacity_in(a.elements.len(), self.cx.arena);
                for el in &a.elements {
                    let v = match el {
                        ArrayExpressionElement::Elision(_) => {
                            self.b.oddball_constant(Oddball::Hole)
                        }
                        ArrayExpressionElement::SpreadElement(_) => return None,
                        other => self.boilerplate_value(other.to_expression(), depth + 1)?,
                    };
                    elems.push(Some(v));
                }
                Some(self.b.array_boilerplate(&elems))
            }
            Expression::ObjectExpression(o) if depth < 4 => {
                let mut props = Vec::with_capacity_in(o.properties.len(), self.cx.arena);
                let mut seen = SeenKeys::new(o.properties.len());
                for p in &o.properties {
                    // A method, getter, setter or spread gives no boilerplate.
                    let ObjectPropertyKind::ObjectProperty(p) = p else {
                        return None;
                    };
                    if p.key.is_computed() {
                        return None;
                    }
                    let key = literal::property_name(&p.key, &mut self.b)?;
                    if literal::is_proto_key(self.b.text(key))
                        || !seen.insert(key, self.b.known_constant(key), &props)
                    {
                        return None;
                    }
                    let v = self.boilerplate_value(&p.value, depth + 1)?;
                    // After the constants of the value: the order of the constant pool.
                    let k = self.b.id_constant(key);
                    props.push((k, Some(v)));
                }
                Some(self.b.object_boilerplate(&props))
            }
            _ => None,
        }
    }

    fn array(&mut self, a: &'a ArrayExpression<'a>) -> Gen {
        let elems = &a.elements;
        if elems.is_empty() {
            let s = self.slot(FeedbackSlotKind::Literal);
            self.b.create_empty_array_literal(s);
            return Ok(());
        }
        if let [ArrayExpressionElement::SpreadElement(s)] = elems.as_slice() {
            self.expr(&s.argument)?;
            self.expr_pos(s.span.start);
            self.b.create_array_from_iterable();
            return Ok(());
        }
        let first_spread = elems
            .iter()
            .position(|e| matches!(e, ArrayExpressionElement::SpreadElement(_)))
            .unwrap_or(elems.len());
        let mut consts = Vec::with_capacity_in(first_spread, self.cx.arena);
        let mut has_computed = false;
        let mut nested = false;
        for el in &elems[..first_spread] {
            match el {
                ArrayExpressionElement::Elision(_) => {
                    consts.push(Some(self.b.oddball_constant(Oddball::Hole)));
                }
                other => {
                    let e = other.to_expression();
                    let v = self.boilerplate_value(e, 0);
                    nested |= v.is_some()
                        && matches!(
                            e,
                            Expression::ArrayExpression(_) | Expression::ObjectExpression(_)
                        );
                    has_computed |= v.is_none();
                    consts.push(v);
                }
            }
        }
        let k = self.b.array_boilerplate(&consts);
        drop(consts);
        let s = self.slot(FeedbackSlotKind::Literal);
        self.expr_pos(a.span.start);
        self.b.create_array_literal(k, s, u8::from(!nested));
        if !has_computed && first_spread == elems.len() {
            return Ok(());
        }
        let m = self.mark();
        let arr = self.temp();
        let idx = self.temp();
        self.b.star(arr);
        let store = self.slot(FeedbackSlotKind::StoreInArrayLiteral);
        if has_computed {
            for i in 0..first_spread {
                if self.b.computed_element(k, i) {
                    self.smi(i as i32);
                    self.b.star(idx);
                    self.expr(elems[i].to_expression())?;
                    self.b.sta_in_array_literal(arr, idx, store);
                }
            }
        }
        if first_spread < elems.len() {
            self.smi(first_spread as i32);
            self.b.star(idx);
            let inc = self.slot(FeedbackSlotKind::BinaryOp);
            for el in &elems[first_spread..] {
                match el {
                    ArrayExpressionElement::SpreadElement(sp) => {
                        self.expr(&sp.argument)?;
                        self.spread_into_array(arr, idx, sp.span.start);
                    }
                    ArrayExpressionElement::Elision(_) => {
                        self.b.ldar(idx).inc(inc).star(idx);
                    }
                    other => {
                        self.expr(other.to_expression())?;
                        self.b.sta_in_array_literal(arr, idx, store);
                        self.b.ldar(idx).inc(inc).star(idx);
                    }
                }
            }
            // A hole writes no element, so `length` is written if nothing but spreads, which can be
            // empty, comes after the last hole: `[...a, ,]`, `[...a, , ...b]`.
            let last = elems[first_spread..]
                .iter()
                .rfind(|e| !matches!(e, ArrayExpressionElement::SpreadElement(_)));
            if matches!(last, Some(ArrayExpressionElement::Elision(_))) {
                let k = self.str_const("length");
                let s = self.slot(FeedbackSlotKind::StoreNamed);
                self.b.ldar(idx).set_named_property(arr, k, s);
            }
        }
        self.b.ldar(arr);
        self.release(m);
        Ok(())
    }

    /// Append the elements of the iterable in the accumulator to `arr` at `idx`.
    pub(crate) fn spread_into_array(&mut self, arr: Register, idx: Register, at: u32) {
        let m = self.mark();
        let iter = self.temp();
        let next = self.temp();
        let value = self.temp();
        self.get_iterator(iter, next, at);
        self.loop_depth += 1;
        let header = self.b.bound_label();
        let done = self.b.new_label();
        self.iterator_step(iter, next, value, done, at);
        let store = self.slot(FeedbackSlotKind::StoreInArrayLiteral);
        let inc = self.slot(FeedbackSlotKind::BinaryOp);
        self.b.ldar(value).sta_in_array_literal(arr, idx, store);
        self.b.ldar(idx).inc(inc).star(idx);
        self.jump_loop(header);
        self.b.bind(done);
        self.loop_depth -= 1;
        self.release(m);
    }

    fn object(&mut self, o: &'a ObjectExpression<'a>) -> Gen {
        let props = &o.properties;
        if props.is_empty() {
            self.b.create_empty_object_literal();
            return Ok(());
        }
        // The boilerplate: a prefix of plain properties and methods with distinct static keys
        // (a method is a deferred entry: its closure is made after the literal).
        let mut entries = Vec::with_capacity_in(props.len(), self.cx.arena);
        let mut deferred = 0;
        let mut seen = SeenKeys::new(props.len());
        let mut nested = false;
        let mut i = 0;
        while i < props.len() {
            let (key, value) = match &props[i] {
                ObjectPropertyKind::ObjectProperty(p) => (&p.key, Some(&p.value)),
                ObjectPropertyKind::MethodProperty(m) => match m.kind {
                    ObjectMethodKind::Method => (&m.key, None),
                    ObjectMethodKind::Get | ObjectMethodKind::Set => break,
                },
                ObjectPropertyKind::SpreadProperty(_) => break,
            };
            if key.is_computed() {
                break;
            }
            let Some(key) = literal::property_name(key, &mut self.b) else {
                break;
            };
            if literal::is_proto_key(self.b.text(key))
                || !seen.insert(key, self.b.known_constant(key), &entries)
            {
                break;
            }
            let v = value.and_then(|value| self.boilerplate_value(value, 0));
            nested |= v.is_some()
                && matches!(
                    value,
                    Some(Expression::ArrayExpression(_) | Expression::ObjectExpression(_))
                );
            deferred += usize::from(v.is_none());
            // After the constants of the value: the order of the constant pool.
            entries.push((self.b.id_constant(key), v));
            i += 1;
        }
        drop(seen);
        if !entries.is_empty() && deferred == 0 && i == props.len() {
            let k = self.b.object_boilerplate(&entries);
            drop(entries);
            let s = self.slot(FeedbackSlotKind::Literal);
            self.expr_pos(o.span.start);
            self.b.create_object_literal(k, s, u8::from(!nested));
            return Ok(());
        }
        let m = self.mark();
        let obj = self.temp();
        self.expr_pos(o.span.start);
        let plain = entries.len();
        let mut boilerplate = None;
        if entries.is_empty() {
            drop(entries);
            if let ObjectPropertyKind::SpreadProperty(sp) = &props[0] {
                let src = self.expr_to_temp(&sp.argument)?;
                let s = self.slot(FeedbackSlotKind::CloneObject);
                self.expr_pos(sp.span.start);
                self.b.clone_object(src, 0, s).star(obj);
                i = 1;
            } else {
                self.b.create_empty_object_literal().star(obj);
            }
        } else {
            let k = self.b.object_boilerplate(&entries);
            drop(entries);
            let s = self.slot(FeedbackSlotKind::Literal);
            self.b
                .create_object_literal(k, s, u8::from(!nested))
                .star(obj);
            boilerplate = Some(k);
        }
        // The deferred entries, in order: those with no value in the boilerplate.
        for (j, prop) in props[..plain].iter().enumerate() {
            if deferred == 0 {
                break;
            }
            let Some(key) = boilerplate.and_then(|k| self.b.computed_property(k, j)) else {
                continue;
            };
            deferred -= 1;
            match prop {
                ObjectPropertyKind::ObjectProperty(p) => {
                    self.named_value(&p.value, Some(Name::Id(key)))?
                }
                ObjectPropertyKind::MethodProperty(m) => {
                    self.method_value(m, obj, Some(Name::Id(key)))?
                }
                ObjectPropertyKind::SpreadProperty(_) => {
                    unreachable!("deferred entries are properties and methods")
                }
            }
            let k = self.b.id_constant(key);
            let s = self.slot(FeedbackSlotKind::DefineNamedOwn);
            self.b.define_named_own_property(obj, k, s);
        }
        for p in &props[i..] {
            match p {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    let src = self.expr_to_temp(&sp.argument)?;
                    self.runtime_with_at(
                        RuntimeId::CopyDataProperties,
                        &[obj, src],
                        Some(sp.span.start),
                    );
                }
                ObjectPropertyKind::ObjectProperty(p) => self.object_property(p, obj)?,
                ObjectPropertyKind::MethodProperty(m) => self.object_method(m, obj)?,
            }
        }
        self.b.ldar(obj);
        self.release(m);
        Ok(())
    }

    /// `acc = the closure of the method m` (it gets its home object when it uses `super`).
    fn method_value(
        &mut self,
        m: &'a ObjectMethodProperty<'a>,
        obj: Register,
        name: Option<Name<'a>>,
    ) -> Gen {
        let id = self.closure(&m.value, name)?;
        self.create_closure(id);
        if self.sa.function(id).home_object.is_some() {
            let mark = self.mark();
            let t = self.temp();
            self.b.star(t);
            self.runtime_with(RuntimeId::SetHomeObject, &[t, obj]);
            self.b.ldar(t);
            self.release(mark);
        }
        Ok(())
    }

    fn object_property(&mut self, p: &'a ObjectProperty<'a>, obj: Register) -> Gen {
        let m = self.mark();
        let name = literal::property_name(&p.key, &mut self.b);
        // `__proto__: v` sets the prototype.
        if !p.key.is_computed()
            && !p.shorthand
            && name.is_some_and(|k| literal::is_proto_key(self.b.text(k)))
        {
            let v = self.expr_to_temp(&p.value)?;
            self.runtime_with(RuntimeId::SetPrototypeInLiteral, &[obj, v]);
            self.release(m);
            return Ok(());
        }
        match name {
            Some(key) => {
                self.named_value(&p.value, Some(Name::Id(key)))?;
                let k = self.b.id_constant(key);
                let s = self.slot(FeedbackSlotKind::DefineNamedOwn);
                self.b.define_named_own_property(obj, k, s);
            }
            None => {
                let key = self.property_key_to_reg(&p.key)?;
                let anonymous = self.keyed_named_value(&p.value, key)?;
                let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
                self.b
                    .define_keyed_own_property_in_literal(obj, key, u8::from(anonymous), s);
            }
        }
        self.release(m);
        Ok(())
    }

    /// A method, getter or setter of an object literal.
    fn object_method(&mut self, p: &'a ObjectMethodProperty<'a>, obj: Register) -> Gen {
        let m = self.mark();
        let name = literal::property_name(&p.key, &mut self.b);
        match p.kind {
            ObjectMethodKind::Method => match name {
                Some(key) => {
                    self.method_value(p, obj, Some(Name::Id(key)))?;
                    let k = self.b.id_constant(key);
                    let s = self.slot(FeedbackSlotKind::DefineNamedOwn);
                    self.b.define_named_own_property(obj, k, s);
                }
                None => {
                    let key = self.property_key_to_reg(&p.key)?;
                    self.method_value(p, obj, None)?;
                    let s = self.slot(FeedbackSlotKind::DefineKeyedOwn);
                    self.b.define_keyed_own_property_in_literal(obj, key, 1, s);
                }
            },
            ObjectMethodKind::Get | ObjectMethodKind::Set => {
                let args = self.temps(4);
                self.b.mov(obj, args.get(0));
                let fn_name = match name {
                    Some(key) => {
                        let k = self.b.id_constant(key);
                        self.b.lda_constant(k).star(args.get(1));
                        let prefix = if p.kind == ObjectMethodKind::Get {
                            "get "
                        } else {
                            "set "
                        };
                        let name = literal::prefixed(prefix, self.b.text(key));
                        Some(Name::Id(self.b.string_id(name)))
                    }
                    None => {
                        self.property_key_into(&p.key, args.get(1))?;
                        None
                    }
                };
                let (fn_reg, other) = if p.kind == ObjectMethodKind::Get {
                    (args.get(2), args.get(3))
                } else {
                    (args.get(3), args.get(2))
                };
                self.method_value(p, obj, fn_name)?;
                self.b.star(fn_reg).lda_undefined().star(other);
                self.runtime(RuntimeId::DefineAccessorInLiteral, args);
            }
        }
        self.release(m);
        Ok(())
    }

    /// A computed (or numeric) property key: `ToPropertyKey(key)` in a new temporary.
    pub(crate) fn property_key_to_reg(&mut self, key: &'a PropertyKey<'a>) -> Gen<Register> {
        let r = self.temp();
        self.property_key_into(key, r)?;
        Ok(r)
    }

    pub(crate) fn property_key_into(&mut self, key: &'a PropertyKey<'a>, r: Register) -> Gen {
        match literal::property_name(key, &mut self.b) {
            Some(name) => {
                let k = self.b.id_constant(name);
                self.b.lda_constant(k).star(r);
            }
            None => {
                if let PropertyKey::PrivateIdentifier(p) = key {
                    return self.private_key_into(p, r);
                }
                self.key_to_name(key)?;
                self.b.star(r);
            }
        }
        Ok(())
    }

    /// `ToName(key)` in the accumulator, for a key with no name at compile time
    /// ([`literal::property_name`] is `None`): the key evaluated as an expression, then ToName.
    /// A non-computed numeric or BigInt key (`1.5`, `1n`; its own variant since oxc 0.160.0)
    /// is loaded as `expr` loads the same literal. No `_` arm: a new key form fails the build.
    pub(crate) fn key_to_name(&mut self, key: &'a PropertyKey<'a>) -> Gen {
        match key {
            PropertyKey::StaticNumericLiteral(n) => {
                self.enter(n.span)?;
                self.number(n.value);
                self.leave();
                self.expr_pos(n.span.start);
            }
            PropertyKey::StaticBigIntLiteral(n) => {
                self.enter(n.span)?;
                let k = self
                    .b
                    .bigint_constant(literal::bigint_from_decimal(n.value.as_str()));
                self.b.lda_constant(k);
                self.leave();
                self.expr_pos(n.span.start);
            }
            PropertyKey::StaticIdentifier(_)
            | PropertyKey::StaticStringLiteral(_)
            | PropertyKey::PrivateIdentifier(_) => {
                return Err(super::internal(
                    "ToName of a key with a name or a private name",
                ));
            }
            match_expression!(PropertyKey) => {
                let e = key.to_expression();
                self.expr(e)?;
                self.expr_pos(e.span().start);
            }
        }
        self.b.to_name();
        Ok(())
    }

    // ---- Member access ----

    fn super_parts(&mut self, sup: Span) -> Gen<(Register, Register)> {
        let this_ref = self.implicit(sup.start, ImplicitRef::This)?;
        let home_ref = self.implicit(sup.start, ImplicitRef::HomeObject)?;
        let this = self.temp();
        self.load_ref(this_ref, false);
        self.b.star(this);
        let home = self.temp();
        self.load_ref(home_ref, false);
        self.b.star(home);
        Ok((this, home))
    }

    /// Evaluate the object (and key) of a member expression used as an assignment target. The
    /// object is always copied: the right side may write a local (G4). Optional links jump to
    /// the chain end when the object is nullish.
    pub(crate) fn member_ref(&mut self, m: &'a MemberExpression<'a>) -> Gen<MemberRef> {
        match m {
            MemberExpression::StaticMemberExpression(s) => {
                let name = self.str_const(s.property.name.as_str());
                if let Expression::Super(sup) = &s.object {
                    let (this, home) = self.super_parts(sup.span)?;
                    return Ok(MemberRef::SuperNamed {
                        this,
                        home,
                        name,
                        pin: None,
                    });
                }
                let obj = self.member_object(&s.object, None, s.optional, false)?;
                Ok(MemberRef::Named { obj, name })
            }
            MemberExpression::ComputedMemberExpression(c) => {
                if let Expression::Super(_) = &c.object {
                    return self.member_ref_of_computed(c);
                }
                let obj = self.member_object(&c.object, None, c.optional, false)?;
                let key = self.expr_to_temp(&c.expression)?;
                Ok(MemberRef::Keyed { obj, key })
            }
            MemberExpression::PrivateFieldExpression(p) => self.private_member_ref(p),
        }
    }

    /// The object of a member expression in a register. A plain local is used directly when
    /// `may_alias` and `later` (the key) cannot write it (G4).
    fn member_object(
        &mut self,
        object: &'a Expression<'a>,
        later: Option<&Expression<'_>>,
        optional: bool,
        may_alias: bool,
    ) -> Gen<Register> {
        if may_alias
            && !optional
            && later.is_none_or(write_free)
            && let Some(r) = self.local_register(object)
        {
            return Ok(r);
        }
        let r = self.temp();
        self.expr(object)?;
        if optional {
            self.optional_check()?;
        }
        self.b.star(r);
        Ok(r)
    }

    /// Jump to the end of the current optional chain if the accumulator is nullish.
    fn optional_check(&mut self) -> Gen {
        let Some(end) = self.chain_end else {
            return Err(super::internal("optional link outside a chain"));
        };
        self.b.jump_if_undefined_or_null(end);
        Ok(())
    }

    /// `acc = value of the evaluated member reference`.
    pub(crate) fn load_member(&mut self, r: MemberRef, at: u32) {
        match r {
            MemberRef::Named { obj, name } => {
                let s = self.slot(FeedbackSlotKind::LoadNamed);
                self.expr_pos(at);
                self.b.get_named_property(obj, name, s);
            }
            MemberRef::Keyed { obj, key } => {
                let s = self.slot(FeedbackSlotKind::LoadKeyed);
                self.b.ldar(key);
                self.expr_pos(at);
                self.b.get_keyed_property(obj, s);
            }
            MemberRef::SuperNamed {
                this,
                home,
                name,
                pin,
            } => {
                self.super_base_check(home, pin);
                let s = self.slot(FeedbackSlotKind::LoadNamed);
                self.b.ldar(home);
                self.expr_pos(at);
                self.b.get_named_property_from_super(this, name, s);
            }
            MemberRef::SuperKeyed {
                this,
                home,
                key,
                pin,
            } => {
                self.super_base_check(home, pin);
                self.runtime_with_at(RuntimeId::LoadKeyedFromSuper, &[this, home, key], Some(at));
            }
            MemberRef::PrivateBranded {
                obj,
                brand,
                get,
                set,
                at,
                ..
            } => self.private_branded_load(obj, brand, get, set.is_none(), at),
        }
    }

    /// `obj[args[2]] = args[3]` in strict code of a sloppy function: `StoreToSuper` with the hole as
    /// its home object.
    fn store_strict(&mut self, obj: Register, args: RegisterList, at: u32) {
        self.b
            .mov(obj, args.get(0))
            .lda_the_hole()
            .star(args.get(1));
        self.expr_pos(at);
        self.runtime(RuntimeId::StoreToSuper, args);
    }

    /// PutValue of the accumulator into the member reference. Keeps the value in the
    /// accumulator when `keep`.
    pub(crate) fn store_member(&mut self, r: MemberRef, at: u32, keep: bool) {
        let m = self.mark();
        let saved = keep.then(|| {
            let t = self.temp();
            self.b.star(t);
            t
        });
        match r {
            // Strict code in a sloppy function (a class heritage or computed key): the store
            // opcodes take the strictness of the function.
            MemberRef::Named { obj, name } if self.strict() && !self.info.strict => {
                let args = self.temps(4);
                self.b
                    .star(args.get(3))
                    .lda_constant(name)
                    .star(args.get(2));
                self.store_strict(obj, args, at);
            }
            MemberRef::Keyed { obj, key } if self.strict() && !self.info.strict => {
                let args = self.temps(4);
                self.b.star(args.get(3)).mov(key, args.get(2));
                self.store_strict(obj, args, at);
            }
            MemberRef::Named { obj, name } => {
                let s = self.slot(FeedbackSlotKind::StoreNamed);
                self.expr_pos(at);
                self.b.set_named_property(obj, name, s);
            }
            MemberRef::Keyed { obj, key } => {
                let s = self.slot(FeedbackSlotKind::StoreKeyed);
                self.expr_pos(at);
                self.b.set_keyed_property(obj, key, s);
            }
            MemberRef::SuperNamed {
                this,
                home,
                name,
                pin,
            } => {
                let args = self.temps(4);
                self.b.star(args.get(3));
                self.super_base_check(home, pin);
                self.b.mov(this, args.get(0)).mov(home, args.get(1));
                self.b.lda_constant(name).star(args.get(2));
                self.expr_pos(at);
                self.runtime(RuntimeId::StoreToSuper, args);
            }
            MemberRef::SuperKeyed {
                this,
                home,
                key,
                pin,
            } => {
                let args = self.temps(4);
                self.b.star(args.get(3));
                self.super_base_check(home, pin);
                self.b
                    .mov(this, args.get(0))
                    .mov(home, args.get(1))
                    .mov(key, args.get(2));
                self.expr_pos(at);
                self.runtime(RuntimeId::StoreToSuper, args);
            }
            MemberRef::PrivateBranded {
                obj,
                brand,
                set,
                name,
                at,
                ..
            } => self.private_branded_store(obj, brand, set, name, at),
        }
        if let Some(t) = saved {
            self.b.ldar(t);
        }
        self.release(m);
    }

    fn static_member(&mut self, s: &'a StaticMemberExpression<'a>) -> Gen {
        let m = self.mark();
        let name = self.str_const(s.property.name.as_str());
        if let Expression::Super(sup) = &s.object {
            let (this, home) = self.super_parts(sup.span)?;
            self.load_member(
                MemberRef::SuperNamed {
                    this,
                    home,
                    name,
                    pin: None,
                },
                s.property.span.start,
            );
        } else {
            let obj = self.member_object(&s.object, None, s.optional, true)?;
            self.load_member(MemberRef::Named { obj, name }, s.property.span.start);
        }
        self.release(m);
        Ok(())
    }

    fn computed_member(&mut self, c: &'a ComputedMemberExpression<'a>) -> Gen {
        let m = self.mark();
        if let Expression::Super(_) = &c.object {
            let r = self.member_ref_of_computed(c)?;
            self.load_member(r, c.expression.span().start);
        } else {
            let obj = self.member_object(&c.object, Some(&c.expression), c.optional, true)?;
            self.expr(&c.expression)?;
            let s = self.slot(FeedbackSlotKind::LoadKeyed);
            self.expr_pos(c.expression.span().start);
            self.b.get_keyed_property(obj, s);
        }
        self.release(m);
        Ok(())
    }

    fn member_ref_of_computed(&mut self, c: &'a ComputedMemberExpression<'a>) -> Gen<MemberRef> {
        let Expression::Super(sup) = &c.object else {
            unreachable!("super member")
        };
        let this_ref = self.implicit(sup.span.start, ImplicitRef::This)?;
        let this = self.temp();
        self.load_ref(this_ref, false);
        self.b.star(this);
        // The reference keeps the key value: GetValue and PutValue convert it (ECMA-262
        // SuperProperty evaluation), so `super[k] = v` evaluates `v` before ToPropertyKey(k).
        // LoadKeyedFromSuper and StoreToSuper convert it.
        let key = self.temp();
        self.expr(&c.expression)?;
        self.b.star(key);
        let home_ref = self.implicit(sup.span.start, ImplicitRef::HomeObject)?;
        let home = self.temp();
        self.load_ref(home_ref, false);
        self.b.star(home);
        Ok(MemberRef::SuperKeyed {
            this,
            home,
            key,
            pin: None,
        })
    }

    /// A `super` member target whose GetValue or PutValue comes after other code (the right
    /// side, ToPropertyKey of the key, ToNumeric of the old value, an iterator step) keeps the
    /// base it has now (ECMA-262 §13.3.7.3 MakeSuperPropertyReference step 3, GetSuperBase;
    /// test262 `prop-expr-getsuperbase-before-topropertykey-*.js`, staging/sm
    /// `superPropOrdering.js`). `GetNamedPropertyFromSuper`, `LoadKeyedFromSuper` and
    /// `StoreToSuper` read the base as the prototype of the home object when they run, and that
    /// code may change it. So the reference reads the base now into `pin` ([scratch, base]),
    /// and [`Self::super_base_check`] runs before each later GetValue or PutValue:
    ///
    /// ```text
    /// Ldar r_home; GetSuperConstructor r_base     ([[GetPrototypeOf]] of the home object, an
    ///                                               ordinary object: GetSuperBase; no code runs)
    /// ```
    ///
    /// Other references are returned as they are.
    pub(crate) fn pin_super_base(&mut self, m: MemberRef) -> MemberRef {
        let (MemberRef::SuperNamed { home, .. } | MemberRef::SuperKeyed { home, .. }) = m else {
            return m;
        };
        let pin = self.temps(2);
        self.b.ldar(home).get_super_constructor(pin.get(1));
        match m {
            MemberRef::SuperNamed {
                this, home, name, ..
            } => MemberRef::SuperNamed {
                this,
                home,
                name,
                pin: Some(pin),
            },
            MemberRef::SuperKeyed {
                this, home, key, ..
            } => MemberRef::SuperKeyed {
                this,
                home,
                key,
                pin: Some(pin),
            },
            other => other,
        }
    }

    /// GetValue's key conversion for `super[k] op= v`, `super[k]++` and `super[k] ??= v`
    /// (ECMA-262 GetValue step 3.c; the key stays converted for PutValue). An object key is
    /// converted once, after a check for a null base (step 3.a: the TypeError of
    /// LoadKeyedFromSuper comes first, with no conversion). Its `toString` may change the home
    /// object's prototype, so the base check follows. A primitive key is left as it is:
    /// ToPropertyKey of it runs no code, so the base cannot have moved and the two super
    /// operations may each convert it (as `key_once` does for `o[k]`):
    ///
    /// ```text
    ///           Ldar r_key; JumpIfJSReceiver L_object; Jump L_read
    /// L_object: Ldar r_base; JumpIfNull L_read
    ///           Ldar r_key; ToName; Star r_key; <super_base_check>
    /// L_read:   ... LoadKeyedFromSuper
    /// ```
    fn super_key_once(&mut self, home: Register, key: Register, pin: Option<RegisterList>) {
        let (object, read) = (self.b.new_label(), self.b.new_label());
        self.b.ldar(key).jump_if_js_receiver(object);
        self.b.jump(read);
        self.b.bind(object);
        if let Some(pin) = pin {
            self.b.ldar(pin.get(1)).jump_if_null(read);
        }
        self.b.ldar(key).to_name().star(key);
        self.super_base_check(home, pin);
        self.b.bind(read);
    }

    /// Before a GetValue or PutValue of a `super` reference with a `pin` (see
    /// [`Self::pin_super_base`]): if the prototype of `home` is still the base, the super
    /// operation reads that base from `home`, as without a pin. Else (code since the reference
    /// changed it) `home` becomes a new object whose prototype is the base; nothing else sees
    /// that object, so the check passes for it from then on. The usual path allocates nothing:
    ///
    /// ```text
    ///         Ldar r_home; GetSuperConstructor r_scratch; Ldar r_scratch
    ///         TestReferenceEqual r_base; JumpIfTrue L_same
    ///         CreateEmptyObjectLiteral; Star r_scratch
    ///         CallRuntime SetPrototypeInLiteral, r_scratch-r_base   (the base: an object or null)
    ///         Mov r_scratch, r_home
    /// L_same:
    /// ```
    fn super_base_check(&mut self, home: Register, pin: Option<RegisterList>) {
        let Some(pin) = pin else {
            return;
        };
        let (scratch, base) = (pin.get(0), pin.get(1));
        let same = self.b.new_label();
        self.b.ldar(home).get_super_constructor(scratch);
        self.b.ldar(scratch).test_reference_equal(base);
        self.b.jump_if_true(same);
        self.b.create_empty_object_literal().star(scratch);
        self.runtime(RuntimeId::SetPrototypeInLiteral, pin);
        self.b.mov(scratch, home);
        self.b.bind(same);
    }

    fn chain(&mut self, c: &'a ChainExpression<'a>) -> Gen {
        let nullish = self.b.new_label();
        let saved = self.chain_end.replace(nullish);
        let result = match &c.expression {
            ChainElement::CallExpression(call) => self.call(call),
            ChainElement::TSNonNullExpression(t) => self.expr(&t.expression),
            other => {
                let m = other.to_member_expression();
                match m {
                    MemberExpression::StaticMemberExpression(s) => self.static_member(s),
                    MemberExpression::ComputedMemberExpression(cm) => self.computed_member(cm),
                    MemberExpression::PrivateFieldExpression(p) => self.private_get(p),
                }
            }
        };
        self.chain_end = saved;
        result?;
        let done = self.b.new_label();
        self.b.jump(done);
        self.b.bind(nullish);
        self.b.lda_undefined();
        self.b.bind(done);
        Ok(())
    }

    // ---- Calls ----

    /// Evaluate the callee into `callee`. For a property call returns a list of `1 + n`
    /// registers whose first one holds the receiver.
    fn callee_and_receiver(
        &mut self,
        callee_expr: &'a Expression<'a>,
        callee: Register,
        n: u32,
    ) -> Gen<Option<RegisterList>> {
        let inner = callee_expr.without_parentheses();
        // `(a?.b)()`: an optional chain that ends in a property access is still a reference,
        // so the call gets its receiver. A nullish base gives an undefined callee (the call
        // throws a TypeError).
        if let Expression::ChainExpression(chain) = inner
            && let Some(member) = chain.expression.as_member_expression()
        {
            let nullish = self.b.new_label();
            let saved = self.chain_end.replace(nullish);
            let list = self.member_callee(member, callee, n);
            self.chain_end = saved;
            let list = list?;
            let done = self.b.new_label();
            self.b.jump(done);
            self.b.bind(nullish);
            self.b.lda_undefined().star(callee);
            self.b.bind(done);
            return Ok(Some(list));
        }
        let member = match inner {
            Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_) => inner.as_member_expression(),
            _ => None,
        };
        let Some(member) = member else {
            // A dynamic lookup (`with`, sloppy direct eval): lookup.rs.
            if let Expression::Identifier(id) = inner
                && matches!(
                    self.reference_of(id)?.resolution,
                    Resolution::Dynamic { .. }
                )
            {
                return self.dynamic_callee(callee_expr, id, callee, n);
            }
            self.expr(callee_expr)?;
            self.b.star(callee);
            return Ok(None);
        };
        self.member_callee(member, callee, n).map(Some)
    }

    /// Evaluate the callee of a property call into `callee`. Returns a list of `1 + n`
    /// registers whose first one holds the receiver.
    fn member_callee(
        &mut self,
        member: &'a MemberExpression<'a>,
        callee: Register,
        n: u32,
    ) -> Gen<RegisterList> {
        let list = self.temps(1 + n);
        match member {
            MemberExpression::StaticMemberExpression(s) => {
                let name = self.str_const(s.property.name.as_str());
                if let Expression::Super(sup) = &s.object {
                    let m = self.mark();
                    let (this, home) = self.super_parts(sup.span)?;
                    self.load_member(
                        MemberRef::SuperNamed {
                            this,
                            home,
                            name,
                            pin: None,
                        },
                        s.property.span.start,
                    );
                    self.b.star(callee).mov(this, list.get(0));
                    self.release(m);
                } else {
                    self.expr(&s.object)?;
                    if s.optional {
                        self.optional_check()?;
                    }
                    self.b.star(list.get(0));
                    self.load_member(
                        MemberRef::Named {
                            obj: list.get(0),
                            name,
                        },
                        s.property.span.start,
                    );
                    self.b.star(callee);
                }
            }
            MemberExpression::ComputedMemberExpression(c) => {
                if let Expression::Super(_) = &c.object {
                    let m = self.mark();
                    let r = self.member_ref_of_computed(c)?;
                    self.load_member(r, c.expression.span().start);
                    self.b.star(callee);
                    if let MemberRef::SuperKeyed { this, .. } = r {
                        self.b.mov(this, list.get(0));
                    }
                    self.release(m);
                } else {
                    self.expr(&c.object)?;
                    if c.optional {
                        self.optional_check()?;
                    }
                    self.b.star(list.get(0));
                    self.expr(&c.expression)?;
                    let s = self.slot(FeedbackSlotKind::LoadKeyed);
                    self.expr_pos(c.expression.span().start);
                    self.b.get_keyed_property(list.get(0), s).star(callee);
                }
            }
            MemberExpression::PrivateFieldExpression(p) => {
                self.private_callee(p, callee, list)?;
            }
        }
        Ok(list)
    }

    /// Emit the call: `args` holds the receiver first when `property`.
    fn emit_call(&mut self, callee: Register, args: RegisterList, property: bool, spread: bool) {
        let s = self.slot(FeedbackSlotKind::Call);
        if spread {
            self.b.call_with_spread(callee, args, args.len(), s);
            return;
        }
        if property {
            match args.len() {
                1 => self.b.call_property0(callee, args.get(0), s),
                2 => self.b.call_property1(callee, args.get(0), args.get(1), s),
                3 => self
                    .b
                    .call_property2(callee, args.get(0), args.get(1), args.get(2), s),
                n => self.b.call_property(callee, args, n, s),
            };
        } else {
            match args.len() {
                0 => self.b.call_undefined_receiver0(callee, s),
                1 => self.b.call_undefined_receiver1(callee, args.get(0), s),
                2 => self
                    .b
                    .call_undefined_receiver2(callee, args.get(0), args.get(1), s),
                n => self.b.call_undefined_receiver(callee, args, n, s),
            };
        }
    }

    /// Spread arguments are simple when only the last one is a spread.
    fn spread_kind(args: &[Argument<'_>]) -> (bool, bool) {
        let any = args.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
        let last_only = any
            && args[..args.len() - 1]
                .iter()
                .all(|a| !matches!(a, Argument::SpreadElement(_)));
        (any, last_only)
    }

    /// Evaluate arguments into `list` from index `first`. A spread argument (only the last
    /// one comes here) becomes a new Array of its values at once: ArgumentListEvaluation
    /// (§13.3.8.1) runs GetIterator and the steps while the arguments are evaluated. The
    /// spread operand of CallWithSpread and ConstructWithSpread is always an Array that
    /// bytecode made (this one, the array of `arguments_array`, or the rest array of a
    /// default derived constructor), and the VM spreads it as it is, with no `@@iterator`
    /// call: a second iteration would be observable.
    fn arguments_into(&mut self, args: &'a [Argument<'a>], list: RegisterList, first: u32) -> Gen {
        for (i, a) in args.iter().enumerate() {
            let r = list.get(first + i as u32);
            match a {
                Argument::SpreadElement(s) => {
                    self.expr(&s.argument)?;
                    self.expr_pos(s.span.start);
                    self.b.create_array_from_iterable().star(r);
                }
                other => self.expr_into(other.to_expression(), r)?,
            }
        }
        Ok(())
    }

    /// All arguments as one array (for a spread that is not last): `acc = [...args]`.
    fn arguments_array(&mut self, args: &'a [Argument<'a>], at: u32) -> Gen {
        let m = self.mark();
        let arr = self.temp();
        let idx = self.temp();
        let s = self.slot(FeedbackSlotKind::Literal);
        self.b.create_empty_array_literal(s).star(arr);
        self.b.lda_zero().star(idx);
        let store = self.slot(FeedbackSlotKind::StoreInArrayLiteral);
        let inc = self.slot(FeedbackSlotKind::BinaryOp);
        for a in args {
            match a {
                Argument::SpreadElement(sp) => {
                    self.expr(&sp.argument)?;
                    self.spread_into_array(arr, idx, sp.span.start);
                }
                other => {
                    self.expr(other.to_expression())?;
                    self.b.sta_in_array_literal(arr, idx, store);
                    self.b.ldar(idx).inc(inc).star(idx);
                }
            }
        }
        let _ = at;
        self.b.ldar(arr);
        self.release(m);
        Ok(())
    }

    fn call(&mut self, c: &'a CallExpression<'a>) -> Gen {
        if let Expression::Super(sup) = &c.callee {
            return self.super_call(c, sup.span);
        }
        if is_direct_eval(c) {
            return self.eval_call(c);
        }
        let m = self.mark();
        let callee = self.temp();
        let args = &c.arguments;
        let (any_spread, last_only) = Self::spread_kind(args);
        let n = if any_spread && !last_only {
            1
        } else {
            args.len() as u32
        };
        let receiver = self.callee_and_receiver(&c.callee, callee, n)?;
        if c.optional {
            self.b.ldar(callee);
            self.optional_check()?;
        }
        let at = call_position(c);
        match receiver {
            Some(list) => {
                if any_spread && !last_only {
                    self.arguments_array(args, at)?;
                    self.b.star(list.get(1));
                } else {
                    self.arguments_into(args, list, 1)?;
                }
                self.expr_pos(at);
                self.emit_call(callee, list, true, any_spread);
            }
            None => {
                if any_spread {
                    // CallWithSpread takes the receiver first.
                    let list = self.temps(1 + n);
                    self.b.lda_undefined().star(list.get(0));
                    if last_only {
                        self.arguments_into(args, list, 1)?;
                    } else {
                        self.arguments_array(args, at)?;
                        self.b.star(list.get(1));
                    }
                    self.expr_pos(at);
                    self.emit_call(callee, list, true, true);
                } else {
                    let list = self.temps(n);
                    self.arguments_into(args, list, 0)?;
                    self.expr_pos(at);
                    self.emit_call(callee, list, false, false);
                }
            }
        }
        self.release(m);
        Ok(())
    }

    /// A call `eval(...)` that may be a direct eval. With a spread argument (M3C-2) all the
    /// arguments go into one array (`arguments_array`), the source text for
    /// ResolvePossiblyDirectEval is its element 0 (a keyed load, only when its `length` is not
    /// 0; else undefined), and the call is CallWithSpread with an undefined receiver (or the
    /// `with` base of a Dynamic `eval`).
    fn eval_call(&mut self, c: &'a CallExpression<'a>) -> Gen {
        let (any_spread, _) = Self::spread_kind(&c.arguments);
        let m = self.mark();
        let callee = self.temp();
        let n = if any_spread {
            1
        } else {
            c.arguments.len() as u32
        };
        // A Dynamic `eval` (inside `with` or a sloppy-eval scope) is loaded with its receiver
        // (LoadLookupSlotForCall, M2-P2-L5-OPEN): a `with` object's own `eval` that is not
        // %eval% is then called as a method of that object (§13.3.6.1 step 4, WithBaseObject).
        // Direct eval code does not read its receiver, so the closure from
        // ResolvePossiblyDirectEval gets the same call.
        let dynamic = match c.callee.without_parentheses() {
            Expression::Identifier(id)
                if matches!(
                    self.reference_of(id)?.resolution,
                    Resolution::Dynamic { .. }
                ) =>
            {
                Some(id)
            }
            _ => None,
        };
        let (list, first) = match dynamic {
            Some(id) => {
                let list = self.dynamic_callee(&c.callee, id, callee, n)?;
                (list.expect("dynamic_callee gives a receiver list"), 1)
            }
            None if any_spread => {
                self.expr(&c.callee)?;
                self.b.star(callee);
                // CallWithSpread takes the receiver first.
                let list = self.temps(1 + n);
                self.b.lda_undefined().star(list.get(0));
                (list, 1)
            }
            None => {
                self.expr(&c.callee)?;
                self.b.star(callee);
                (self.temps(n), 0)
            }
        };
        if any_spread {
            self.arguments_array(&c.arguments, call_position(c))?;
            self.b.star(list.get(first));
        } else {
            self.arguments_into(&c.arguments, list, first)?;
        }
        let resolve = self.temps(5);
        self.b.mov(callee, resolve.get(0));
        if any_spread {
            // §13.3.6.1 step 6.b: an empty argument list has no source text (undefined) and
            // reads no element. So element 0 is read only when the array's own `length` is
            // not 0; then it is an own element (StoreInArrayLiteral made it), and the load
            // does not reach `Array.prototype`.
            let skip = self.b.new_label();
            self.b.lda_undefined().star(resolve.get(1));
            let k = self.str_const("length");
            let s = self.slot(FeedbackSlotKind::LoadNamed);
            self.b.get_named_property(list.get(first), k, s);
            self.b.jump_if_to_boolean_false(skip);
            let s = self.slot(FeedbackSlotKind::LoadKeyed);
            self.b.lda_zero();
            self.b.get_keyed_property(list.get(first), s);
            self.b.star(resolve.get(1));
            self.b.bind(skip);
        } else if n > 0 {
            self.b.mov(list.get(first), resolve.get(1));
        } else {
            self.b.lda_undefined().star(resolve.get(1));
        }
        self.b.lda_current_function().star(resolve.get(2));
        let scope = self.cx.context_scope(self.scope);
        self.b.lda_smi(scope.0 as i32).star(resolve.get(3));
        self.b.lda_smi(c.span.start as i32).star(resolve.get(4));
        self.expr_pos(c.span.start);
        self.runtime(RuntimeId::ResolvePossiblyDirectEval, resolve);
        self.b.star(callee);
        self.emit_call(callee, list, first == 1, any_spread);
        self.release(m);
        Ok(())
    }

    fn super_call(&mut self, c: &'a CallExpression<'a>, sup: Span) -> Gen {
        let callee_ref = self.implicit(sup.start, ImplicitRef::Callee)?;
        let nt_ref = self.implicit(sup.start, ImplicitRef::NewTarget)?;
        let this_ref = self.implicit(sup.start, ImplicitRef::This)?;
        let m = self.mark();
        let ctor = self.temp();
        let result = self.temp();
        self.load_ref(callee_ref, false);
        self.b.get_super_constructor(ctor);
        let args = &c.arguments;
        let (any_spread, last_only) = Self::spread_kind(args);
        let n = if any_spread && !last_only {
            1
        } else {
            args.len() as u32
        };
        let list = self.temps(n);
        if any_spread && !last_only {
            self.arguments_array(args, c.span.start)?;
            self.b.star(list.get(0));
        } else {
            self.arguments_into(args, list, 0)?;
        }
        self.expr_pos(sup.start);
        self.b.throw_if_not_super_constructor(ctor);
        self.load_ref(nt_ref, false);
        let s = self.slot(FeedbackSlotKind::Call);
        self.expr_pos(c.span.start);
        if any_spread {
            self.b.construct_with_spread(ctor, list, n, s);
        } else {
            self.b.construct(ctor, list, n, s);
        }
        self.b.star(result);
        match this_ref.resolution {
            Resolution::Binding { binding, hops, .. } => {
                // Bind `this`: it must still be the hole.
                self.load_binding_raw(binding, hops, false);
                self.b.throw_super_already_called_if_not_hole();
                self.b.ldar(result);
                self.store_binding_raw(binding, hops);
                self.b.set_known(binding.0);
                self.fields_after_super(callee_ref, result)?;
            }
            Resolution::Dynamic { .. } => self.eval_bind_this(this_ref, callee_ref, result),
            Resolution::Global => return Err(super::internal("super() without a this binding")),
        }
        self.release(m);
        Ok(())
    }

    /// `super()` in direct eval code (E6, M3-P4): the caller's `this`, `.callee` and
    /// `new.target` are context slots of the derived constructor, reached by name.
    /// BindThisValue (§13.3.7.1 step 8) is `StaLookupSlot "this"`: no source text can assign
    /// to `this`, so the VM gives a store to that name the BindThisValue meaning (a
    /// ReferenceError if `this` is already bound; `slow/lookup.rs`). Then
    /// InitializeInstanceElements(result, F) with F = `.callee`: whether F's class has an
    /// instance initializer is not known here, and `RunClassFieldsInitializer` does nothing
    /// without one. The accumulator holds `this` afterwards.
    fn eval_bind_this(&mut self, this_ref: &Reference, callee_ref: &Reference, result: Register) {
        let k = self.name_const(this_ref.name);
        let flags = u8::from(self.strict_at(this_ref));
        self.b.ldar(result);
        self.expr_pos(this_ref.span.start);
        self.b.sta_lookup_slot(k, flags);
        let m = self.mark();
        let args = self.temps(2);
        self.load_ref(callee_ref, false);
        self.b.star(args.get(0)).mov(result, args.get(1));
        self.expr_pos(callee_ref.span.start);
        self.runtime(RuntimeId::RunClassFieldsInitializer, args);
        self.release(m);
        self.b.ldar(result);
    }

    fn new_expr(&mut self, n: &'a NewExpression<'a>) -> Gen {
        let m = self.mark();
        let ctor = self.expr_to_temp(&n.callee)?;
        let args = &n.arguments;
        let (any_spread, last_only) = Self::spread_kind(args);
        let count = if any_spread && !last_only {
            1
        } else {
            args.len() as u32
        };
        let list = self.temps(count);
        if any_spread && !last_only {
            self.arguments_array(args, n.span.start)?;
            self.b.star(list.get(0));
        } else {
            self.arguments_into(args, list, 0)?;
        }
        let s = self.slot(FeedbackSlotKind::Call);
        self.b.ldar(ctor);
        self.expr_pos(n.span.start);
        if any_spread {
            self.b.construct_with_spread(ctor, list, count, s);
        } else {
            self.b.construct(ctor, list, count, s);
        }
        self.release(m);
        Ok(())
    }

    // ---- Operators ----

    fn emit_arith(&mut self, op: Arith, lhs: Register) {
        let s = self.slot(FeedbackSlotKind::BinaryOp);
        match op {
            Arith::Add => self.b.add(lhs, s),
            Arith::Sub => self.b.sub(lhs, s),
            Arith::Mul => self.b.mul(lhs, s),
            Arith::Div => self.b.div(lhs, s),
            Arith::Mod => self.b.r#mod(lhs, s),
            Arith::Exp => self.b.exp(lhs, s),
            Arith::BitOr => self.b.bitwise_or(lhs, s),
            Arith::BitXor => self.b.bitwise_xor(lhs, s),
            Arith::BitAnd => self.b.bitwise_and(lhs, s),
            Arith::Shl => self.b.shift_left(lhs, s),
            Arith::Sar => self.b.shift_right(lhs, s),
            Arith::Shr => self.b.shift_right_logical(lhs, s),
        };
    }

    fn emit_arith_smi(&mut self, op: Arith, imm: i32) {
        let s = self.slot(FeedbackSlotKind::BinaryOp);
        match op {
            Arith::Add => self.b.add_smi(imm, s),
            Arith::Sub => self.b.sub_smi(imm, s),
            Arith::Mul => self.b.mul_smi(imm, s),
            Arith::Div => self.b.div_smi(imm, s),
            Arith::Mod => self.b.mod_smi(imm, s),
            Arith::Exp => self.b.exp_smi(imm, s),
            Arith::BitOr => self.b.bitwise_or_smi(imm, s),
            Arith::BitXor => self.b.bitwise_xor_smi(imm, s),
            Arith::BitAnd => self.b.bitwise_and_smi(imm, s),
            Arith::Shl => self.b.shift_left_smi(imm, s),
            Arith::Sar => self.b.shift_right_smi(imm, s),
            Arith::Shr => self.b.shift_right_logical_smi(imm, s),
        };
    }

    /// `acc = lhs OP acc` for a compare operator, or the opposite for `!=` and `!==` (the
    /// caller turns it around).
    fn emit_compare(&mut self, op: BinaryOperator, lhs: Register) -> Gen {
        match op {
            BinaryOperator::Equality | BinaryOperator::Inequality => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_equal(lhs, s);
            }
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_equal_strict(lhs, s);
            }
            BinaryOperator::LessThan => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_less_than(lhs, s);
            }
            BinaryOperator::LessEqualThan => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_less_than_or_equal(lhs, s);
            }
            BinaryOperator::GreaterThan => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_greater_than(lhs, s);
            }
            BinaryOperator::GreaterEqualThan => {
                let s = self.slot(FeedbackSlotKind::CompareOp);
                self.b.test_greater_than_or_equal(lhs, s);
            }
            BinaryOperator::In => {
                let s = self.slot(FeedbackSlotKind::HasKeyed);
                self.b.test_in(lhs, s);
            }
            BinaryOperator::Instanceof => {
                let s = self.slot(FeedbackSlotKind::InstanceOf);
                self.b.test_instance_of(lhs, s);
            }
            _ => return Err(super::internal(format!("binary operator {op:?}"))),
        }
        Ok(())
    }

    /// `e` is `null`, `undefined` (X3) or `void` of a literal.
    fn nil(&self, e: &Expression<'_>) -> Option<Nil> {
        match e.without_parentheses() {
            Expression::NullLiteral(_) => Some(Nil::Null),
            Expression::UnaryExpression(u)
                if u.operator == UnaryOperator::Void && plain_literal(e) =>
            {
                Some(Nil::Undefined)
            }
            Expression::Identifier(id) if id.name == "undefined" => {
                let r = self.sa.reference(id.reference_id.get()?)?;
                matches!(r.resolution, Resolution::Global).then_some(Nil::Undefined)
            }
            _ => None,
        }
    }

    /// The literal before `other` may go behind it (X4): `other` is not the start of a
    /// statement, or it starts with an `Ldar`, which cannot throw.
    fn literal_moves(&self, other: &Expression<'_>) -> bool {
        if !self.b.at_statement_start() {
            return true;
        }
        let mut first = other.without_parentheses();
        loop {
            let object = match first {
                // `this.a`, but not `a.b`: a local is an operand of the load of `b`.
                Expression::StaticMemberExpression(m)
                    if self.local_register(&m.object).is_none() =>
                {
                    &m.object
                }
                Expression::ComputedMemberExpression(m)
                    if self.local_register(&m.object).is_none() =>
                {
                    &m.object
                }
                // `a.b()` loads the receiver `a` first.
                Expression::CallExpression(c) => match c.callee.without_parentheses() {
                    Expression::StaticMemberExpression(m) => &m.object,
                    Expression::ComputedMemberExpression(m) => &m.object,
                    callee => callee,
                },
                Expression::UnaryExpression(u) if u.operator != UnaryOperator::Delete => {
                    &u.argument
                }
                Expression::ThisExpression(t) => {
                    let this = self.sa.implicit(t.span.start, ImplicitRef::This);
                    return this.is_some_and(|r| {
                        matches!(
                            r.resolution,
                            Resolution::Binding { binding, .. }
                                if self.binding(binding).location
                                    == BindingLocation::Frame(FrameSlot::Receiver)
                        )
                    });
                }
                e => return self.local_register(e).is_some(),
            };
            first = object.without_parentheses();
        }
    }

    /// The operands of a compare as (operator, left, right), with a literal on the right (X4).
    fn compare_operands(
        &self,
        b: &'a BinaryExpression<'a>,
    ) -> (BinaryOperator, &'a Expression<'a>, &'a Expression<'a>) {
        let literal = |e: &Expression<'_>| plain_literal(e) || self.nil(e).is_some();
        if (b.operator.is_equality() || b.operator.is_compare())
            && literal(&b.left)
            && !literal(&b.right)
            && self.literal_moves(&b.right)
        {
            (turned(b.operator), &b.right, &b.left)
        } else {
            (b.operator, &b.left, &b.right)
        }
    }

    /// A compare operator: `acc =` its answer. True: the opposite of its answer (`!=`, `!==`).
    fn compare(&mut self, b: &'a BinaryExpression<'a>) -> Gen<bool> {
        let (op, left, right) = self.compare_operands(b);
        self.compare_values(op, left, right, b.span.start)?;
        Ok(matches!(
            op,
            BinaryOperator::Inequality | BinaryOperator::StrictInequality
        ))
    }

    /// [`Self::compare`] of the operands `left` and `right`: `!=` and `!==` give the answer of
    /// `==` and `===`.
    fn compare_values(
        &mut self,
        op: BinaryOperator,
        left: &'a Expression<'a>,
        right: &'a Expression<'a>,
        at: u32,
    ) -> Gen {
        if op.is_equality() {
            // `typeof x == "s"` is the same as `===`.
            if let Some((operand, literal)) = typeof_test(left, right) {
                self.typeof_side(left, right, operand)?;
                self.b.test_type_of(literal);
                return Ok(());
            }
            let strict = matches!(
                op,
                BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
            );
            if strict && let Some(nil) = self.nil(right) {
                self.expr(left)?;
                match nil {
                    Nil::Null => self.b.test_null(),
                    Nil::Undefined => self.b.test_undefined(),
                };
                return Ok(());
            }
        }
        let m = self.mark();
        let lhs = self.operand_reg(left, right)?;
        self.expr(right)?;
        self.expr_pos(at);
        self.emit_compare(op, lhs)?;
        self.release(m);
        Ok(())
    }

    fn binary(&mut self, b: &'a BinaryExpression<'a>) -> Gen {
        let Some(op) = arith_of(b.operator) else {
            if self.compare(b)? {
                self.b.logical_not();
            }
            return Ok(());
        };
        let at = b.span.start;
        let smi = match (smi_operand(op, &b.right), smi_operand(op, &b.left)) {
            (Some(imm), _) => Some((&b.left, imm)),
            // X4.
            (None, Some(imm)) if op.commutes() && self.literal_moves(&b.right) => {
                Some((&b.right, imm))
            }
            _ => None,
        };
        if let Some((value, imm)) = smi {
            self.expr(value)?;
            self.expr_pos(at);
            self.emit_arith_smi(op, imm);
            return Ok(());
        }
        let m = self.mark();
        let lhs = self.operand_reg(&b.left, &b.right)?;
        self.expr(&b.right)?;
        self.expr_pos(at);
        self.emit_arith(op, lhs);
        self.release(m);
        Ok(())
    }

    fn logical(&mut self, l: &'a LogicalExpression<'a>) -> Gen {
        let end = self.b.new_label();
        self.expr(&l.left)?;
        match l.operator {
            LogicalOperator::And => self.jump_on_truth(&l.left, end, false),
            LogicalOperator::Or => self.jump_on_truth(&l.left, end, true),
            LogicalOperator::Coalesce => self.jump_if_not_nullish(end),
        }
        self.expr(&l.right)?;
        self.b.bind(end);
        Ok(())
    }

    /// Jump to `target` if ToBoolean of the accumulator, the value of `e`, is `when` (X8).
    fn jump_on_truth(&mut self, e: &Expression<'_>, target: Label, when: bool) {
        match (always_boolean(e), when) {
            (true, true) => self.b.jump_if_true(target),
            (true, false) => self.b.jump_if_false(target),
            (false, true) => self.b.jump_if_to_boolean_true(target),
            (false, false) => self.b.jump_if_to_boolean_false(target),
        };
    }

    /// `value`: the accumulator gets the value of the expression.
    fn conditional(&mut self, c: &'a ConditionalExpression<'a>, value: bool) -> Gen {
        let (else_label, end) = (self.b.new_label(), self.b.new_label());
        self.branch_if_false(&c.test, else_label)?;
        self.keep_start_behind(&c.test);
        self.value_or_effect(&c.consequent, value)?;
        self.b.jump(end);
        self.b.bind(else_label);
        self.value_or_effect(&c.alternate, value)?;
        self.b.bind(end);
        Ok(())
    }

    fn value_or_effect(&mut self, e: &'a Expression<'a>, value: bool) -> Gen {
        if value {
            self.expr(e)
        } else {
            self.expr_unused(e)
        }
    }

    /// Jump to `target` if the accumulator is not null and not undefined.
    fn jump_if_not_nullish(&mut self, target: Label) {
        let nullish = self.b.new_label();
        self.b.jump_if_undefined_or_null(nullish);
        self.b.jump(target);
        self.b.bind(nullish);
    }

    /// Jump to `target` if `e` is falsy (V8 VisitForTest, simplified).
    pub(crate) fn branch_if_false(&mut self, e: &'a Expression<'a>, target: Label) -> Gen {
        self.test(e, target, false, Leaf::Test)
    }

    /// Between the two sides of `!0 && x`, before the `x` of `!0 ? x : y`, before the update of
    /// `for (; !0; x) {}` and after `if (!0) {}`: a test of a literal may write no instruction. The
    /// first instruction of a statement has the position of the statement, so a load takes that place,
    /// and an error in `x` names `x`. Not for a test with a new statement behind it (`while (!0) x;`).
    pub(crate) fn keep_statement_start(&mut self) {
        if self.b.at_statement_start() {
            self.b.lda_true();
        }
    }

    /// [`Self::keep_statement_start`] for `test ? x : y` and `if (test) {}`. Not if `test` is `true` or
    /// `!false` ([`boolean_literal`]): there an error in `x` names the statement, as in V8.
    pub(crate) fn keep_start_behind(&mut self, test: &Expression<'_>) {
        if !boolean_literal(test) {
            self.keep_statement_start();
        }
    }

    /// Jump to `target` if ToBoolean of `e` is `when`.
    fn test(&mut self, e: &'a Expression<'a>, target: Label, when: bool, leaf: Leaf) -> Gen {
        self.enter(e.span())?;
        let result = self.branch(e, target, when, leaf);
        self.leave();
        result
    }

    fn branch(&mut self, e: &'a Expression<'a>, target: Label, when: bool, leaf: Leaf) -> Gen {
        match e {
            Expression::ParenthesizedExpression(p) => {
                self.branch(&p.expression, target, when, leaf)
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                self.test(&u.argument, target, !when, leaf)
            }
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce => {
                let and = l.operator == LogicalOperator::And;
                if and != when {
                    // (a && b) false -> a false or b false; (a || b) true -> a true or b true.
                    self.test(&l.left, target, when, leaf)?;
                    self.keep_statement_start();
                    self.test(&l.right, target, when, leaf)
                } else {
                    let skip = self.b.new_label();
                    self.test(&l.left, skip, !when, leaf)?;
                    self.keep_statement_start();
                    self.test(&l.right, target, when, leaf)?;
                    self.b.bind(skip);
                    Ok(())
                }
            }
            Expression::BooleanLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::NullLiteral(_) => {
                if literal_truth(e) == Some(when) {
                    self.b.jump(target);
                }
                Ok(())
            }
            Expression::BinaryExpression(b)
                if b.operator.is_equality()
                    || b.operator.is_compare()
                    || matches!(b.operator, BinaryOperator::In | BinaryOperator::Instanceof) =>
            {
                self.branch_compare(b, target, when)
            }
            Expression::SequenceExpression(s) => {
                let (last, rest) = s.expressions.split_last().expect("non-empty sequence");
                rest.iter().try_for_each(|x| self.expr_effect(x))?;
                self.test(last, target, when, Leaf::Value)
            }
            _ => {
                match leaf {
                    Leaf::Test => self.expr(e)?,
                    Leaf::Value => self.expr_inner(e, None)?,
                }
                self.jump_on_truth(e, target, when);
                Ok(())
            }
        }
    }

    /// Jump to `target` if the answer of the compare `b` is `when` (X1, X2).
    fn branch_compare(&mut self, b: &'a BinaryExpression<'a>, target: Label, when: bool) -> Gen {
        let (op, left, right) = self.compare_operands(b);
        // Jump if the operands are equal, or if they are not.
        let equal = match op {
            BinaryOperator::Equality | BinaryOperator::StrictEquality => when,
            BinaryOperator::Inequality | BinaryOperator::StrictInequality => !when,
            _ => {
                self.compare_values(op, left, right, b.span.start)?;
                if when {
                    self.b.jump_if_true(target);
                } else {
                    self.b.jump_if_false(target);
                }
                return Ok(());
            }
        };
        let strict = matches!(
            op,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        let nil = match typeof_test(left, right) {
            Some((operand, TypeOfLiteral::Undefined)) => {
                self.typeof_side(left, right, operand)?;
                Some((Nil::Undefined, true))
            }
            Some(_) => None,
            None => match self.nil(right) {
                Some(nil) => {
                    self.expr(left)?;
                    Some((nil, strict))
                }
                None => None,
            },
        };
        match (nil, equal) {
            (Some((Nil::Null, true)), true) => self.b.jump_if_null(target),
            (Some((Nil::Null, true)), false) => self.b.jump_if_not_null(target),
            (Some((Nil::Undefined, true)), true) => self.b.jump_if_undefined(target),
            (Some((Nil::Undefined, true)), false) => self.b.jump_if_not_undefined(target),
            (Some((_, false)), true) => self.b.jump_if_undefined_or_null(target),
            (Some((_, false)), false) => {
                self.jump_if_not_nullish(target);
                return Ok(());
            }
            (None, equal) => {
                self.compare_values(op, left, right, b.span.start)?;
                if equal {
                    self.b.jump_if_true(target)
                } else {
                    self.b.jump_if_false(target)
                }
            }
        };
        Ok(())
    }

    /// `acc = operand` for a compare of `left`, the `typeof operand`, with the literal `right`. An
    /// error has the place of the compare, or of `left` if the literal stands before it (X4).
    fn typeof_side(
        &mut self,
        left: &'a Expression<'a>,
        right: &'a Expression<'a>,
        operand: &'a Expression<'a>,
    ) -> Gen {
        if left.span().start < right.span().start {
            return self.typeof_operand(operand);
        }
        self.enter(left.span())?;
        let result = self.typeof_operand(operand);
        self.leave();
        result
    }

    /// The operand of `typeof`: an unresolvable name gives undefined, not a ReferenceError.
    fn typeof_operand(&mut self, e: &'a Expression<'a>) -> Gen {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let r = self.reference_of(id)?;
                self.load_ref(r, true);
                Ok(())
            }
            _ => self.expr(e),
        }
    }

    fn unary(&mut self, u: &'a UnaryExpression<'a>) -> Gen {
        match u.operator {
            UnaryOperator::Typeof => {
                self.typeof_operand(&u.argument)?;
                let s = self.slot(FeedbackSlotKind::TypeOf);
                self.b.type_of(s);
            }
            UnaryOperator::Void => {
                if !plain_literal(&u.argument) {
                    self.expr_effect(&u.argument)?;
                }
                self.b.lda_undefined();
            }
            UnaryOperator::LogicalNot => self.truth_value(&u.argument, true)?,
            UnaryOperator::UnaryNegation => {
                if let Expression::NumericLiteral(n) = &u.argument {
                    self.number(-n.value);
                    return Ok(());
                }
                self.expr(&u.argument)?;
                let s = self.slot(FeedbackSlotKind::BinaryOp);
                self.expr_pos(u.span.start);
                self.b.negate(s);
            }
            UnaryOperator::UnaryPlus => {
                self.expr(&u.argument)?;
                let s = self.slot(FeedbackSlotKind::BinaryOp);
                self.expr_pos(u.span.start);
                self.b.to_number(s);
            }
            UnaryOperator::BitwiseNot => {
                self.expr(&u.argument)?;
                let s = self.slot(FeedbackSlotKind::BinaryOp);
                self.expr_pos(u.span.start);
                self.b.bitwise_not(s);
            }
            UnaryOperator::Delete => self.delete(u)?,
        }
        Ok(())
    }

    /// `acc = ToBoolean(e)`, or with `not` the opposite of it (X7): the operand of `!`. The value of a
    /// literal is known here, `!` turns `not` around, and a compare gives a boolean already.
    fn truth_value(&mut self, e: &'a Expression<'a>, not: bool) -> Gen {
        if let Some(truth) = literal_truth(e) {
            if truth != not {
                self.b.lda_true();
            } else {
                self.b.lda_false();
            }
            return Ok(());
        }
        match e.without_parentheses() {
            Expression::BinaryExpression(b) if b.operator.is_equality() => {
                // `!(a != b)` is the answer of `a == b`.
                self.enter(e.span())?;
                let opposite = self.compare(b);
                self.leave();
                if opposite? != not {
                    self.b.logical_not();
                }
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                self.enter(e.span())?;
                let result = self.truth_value(&u.argument, !not);
                self.leave();
                result?;
            }
            _ => {
                self.expr(e)?;
                match (always_boolean(e), not) {
                    (true, true) => _ = self.b.logical_not(),
                    (true, false) => {}
                    (false, true) => _ = self.b.to_boolean_logical_not(),
                    (false, false) => _ = self.b.to_boolean(),
                }
            }
        }
        Ok(())
    }

    fn delete(&mut self, u: &'a UnaryExpression<'a>) -> Gen {
        let strict = self.strict();
        let arg = u.argument.without_parentheses();
        match arg {
            Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_) => {
                self.delete_member(arg.as_member_expression().expect("member"), u.span, strict)
            }
            Expression::ChainExpression(c) => {
                let nullish = self.b.new_label();
                let saved = self.chain_end.replace(nullish);
                let result = match &c.expression {
                    ChainElement::StaticMemberExpression(_)
                    | ChainElement::ComputedMemberExpression(_) => {
                        self.delete_member(c.expression.to_member_expression(), u.span, strict)
                    }
                    _ => self.expr(arg).map(|()| {
                        self.b.lda_true();
                    }),
                };
                self.chain_end = saved;
                result?;
                let done = self.b.new_label();
                self.b.jump(done);
                self.b.bind(nullish);
                self.b.lda_true();
                self.b.bind(done);
                Ok(())
            }
            Expression::Identifier(id) => {
                let r = self.reference_of(id)?;
                match r.resolution {
                    Resolution::Binding { .. } => {
                        self.b.lda_false();
                    }
                    Resolution::Global | Resolution::Dynamic { .. } => {
                        let m = self.mark();
                        let name = self.temp();
                        let k = self.name_const(r.name);
                        self.b.lda_constant(k).star(name);
                        self.runtime_with_at(
                            RuntimeId::DeleteLookupSlot,
                            &[name],
                            Some(u.span.start),
                        );
                        self.release(m);
                    }
                }
                Ok(())
            }
            Expression::PrivateFieldExpression(p) => self.private_delete(p),
            _ => {
                self.expr_effect(&u.argument)?;
                self.b.lda_true();
                Ok(())
            }
        }
    }

    fn delete_member(&mut self, m: &'a MemberExpression<'a>, at: Span, strict: bool) -> Gen {
        if let Expression::Super(s) = m.object() {
            return self.delete_super(m, s.span, at);
        }
        let mark = self.mark();
        match m {
            MemberExpression::StaticMemberExpression(s) => {
                let obj = self.member_object(&s.object, None, s.optional, true)?;
                let k = self.str_const(s.property.name.as_str());
                self.b.lda_constant(k);
                self.expr_pos(at.start);
                if strict {
                    self.b.delete_property_strict(obj);
                } else {
                    self.b.delete_property_sloppy(obj);
                }
            }
            MemberExpression::ComputedMemberExpression(c) => {
                let obj = self.member_object(&c.object, Some(&c.expression), c.optional, true)?;
                self.expr(&c.expression)?;
                self.expr_pos(at.start);
                if strict {
                    self.b.delete_property_strict(obj);
                } else {
                    self.b.delete_property_sloppy(obj);
                }
            }
            MemberExpression::PrivateFieldExpression(p) => {
                self.private_delete(p)?;
            }
        }
        self.release(mark);
        Ok(())
    }

    /// `delete super.x` and `delete super[k]` (ECMA-262 §13.5.1.2 step 5.b): the super
    /// reference is evaluated (GetThisBinding, which throws in a derived constructor before
    /// `super()`; then the key expression, with no ToPropertyKey; GetSuperBase runs no code), then
    /// a ReferenceError is thrown. Nothing is deleted and the base is not read (test262
    /// `delete/super-property*.js`, staging/sm `superPropDelete.js`, `superElemDelete.js`).
    /// The error comes from `ThrowReferenceErrorIfHole "super"`: `super` is a reserved word, so
    /// no binding has that name, and the VM gives it the text "Unsupported reference to 'super'"
    /// (node v26.14.0).
    fn delete_super(&mut self, m: &'a MemberExpression<'a>, sup: Span, at: Span) -> Gen {
        let mark = self.mark();
        let this_ref = self.implicit(sup.start, ImplicitRef::This)?;
        self.load_ref(this_ref, false);
        if let MemberExpression::ComputedMemberExpression(c) = m {
            self.expr_effect(&c.expression)?;
        }
        let k = self.str_const("super");
        self.b.lda_the_hole();
        self.expr_pos(at.start);
        self.b.throw_reference_error_if_hole(k);
        // Not reached: the value of the `delete` expression.
        self.b.lda_true();
        self.release(mark);
        Ok(())
    }

    // ---- Assignment and update ----

    /// Evaluate the reference parts of a simple assignment target.
    pub(crate) fn prepare_simple(
        &mut self,
        t: &'a SimpleAssignmentTarget<'a>,
    ) -> Gen<Prepared<'a, 's>> {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                Ok(Prepared::Binding(self.reference_of(id)?))
            }
            SimpleAssignmentTarget::TSAsExpression(e) => self.prepare_expr_target(&e.expression),
            SimpleAssignmentTarget::TSSatisfiesExpression(e) => {
                self.prepare_expr_target(&e.expression)
            }
            SimpleAssignmentTarget::TSNonNullExpression(e) => {
                self.prepare_expr_target(&e.expression)
            }
            SimpleAssignmentTarget::TSTypeAssertion(e) => self.prepare_expr_target(&e.expression),
            other => {
                let m = other.to_member_expression();
                Ok(Prepared::Member(self.member_ref(m)?))
            }
        }
    }

    fn prepare_expr_target(&mut self, e: &'a Expression<'a>) -> Gen<Prepared<'a, 's>> {
        match e.without_parentheses() {
            Expression::Identifier(id) => Ok(Prepared::Binding(self.reference_of(id)?)),
            inner => match inner.as_member_expression() {
                Some(m) => Ok(Prepared::Member(self.member_ref(m)?)),
                None => self.unsupported("assignment target", e.span()),
            },
        }
    }

    pub(crate) fn prepare_target(&mut self, t: &'a AssignmentTarget<'a>) -> Gen<Prepared<'a, 's>> {
        match t.as_simple_assignment_target() {
            Some(s) => self.prepare_simple(s),
            None => Ok(Prepared::Pattern(t.to_assignment_target_pattern())),
        }
    }

    /// PutValue of the accumulator into a prepared target.
    pub(crate) fn put_prepared(&mut self, p: &Prepared<'a, 's>, at: u32, keep: bool) -> Gen {
        match p {
            Prepared::Binding(r) => {
                self.store_ref(r, keep);
                Ok(())
            }
            Prepared::Dynamic { r, regs } => {
                let strict = self.strict_at(r);
                self.store_resolved(r.span.start, *regs, strict);
                Ok(())
            }
            Prepared::GlobalResolved { r, regs } => {
                self.store_global_resolved(r, *regs, keep);
                Ok(())
            }
            Prepared::Member(m) => {
                self.store_member(*m, at, keep);
                Ok(())
            }
            Prepared::Pattern(pat) => {
                let m = self.mark();
                let v = self.temp();
                self.b.star(v);
                self.destructure_assign(pat, v)?;
                if keep {
                    self.b.ldar(v);
                }
                self.release(m);
                Ok(())
            }
        }
    }

    /// `acc = current value of a prepared target`. `key` is the key expression of a computed
    /// member target `o[k]` ([`key_once::computed_key`]).
    fn get_prepared(
        &mut self,
        p: &Prepared<'a, 's>,
        at: u32,
        key: Option<&'a Expression<'a>>,
    ) -> Gen {
        match p {
            Prepared::Binding(r) => self.load_ref(r, false),
            Prepared::Dynamic { r, regs } | Prepared::GlobalResolved { r, regs } => {
                let strict = self.strict_at(r);
                self.load_resolved(r.span.start, *regs, strict);
            }
            Prepared::Member(m) => {
                // GetValue stores the converted key in the reference, so the PutValue that
                // follows does not convert it again (ECMA-262 GetValue step 3.c).
                match (*m, key) {
                    (MemberRef::SuperKeyed { home, key, pin, .. }, _) => {
                        self.super_key_once(home, key, pin)
                    }
                    (MemberRef::Keyed { obj, key }, Some(e)) => self.key_once(obj, key, e)?,
                    _ => {}
                }
                // Each caller reads a target right after `resolve_dynamic`, so only the key's
                // conversion (which checks the base itself) runs between the reference and
                // the read of a `super` target: the read needs no check of its own.
                let m = match *m {
                    MemberRef::SuperNamed {
                        this, home, name, ..
                    } => MemberRef::SuperNamed {
                        this,
                        home,
                        name,
                        pin: None,
                    },
                    MemberRef::SuperKeyed {
                        this, home, key, ..
                    } => MemberRef::SuperKeyed {
                        this,
                        home,
                        key,
                        pin: None,
                    },
                    other => other,
                };
                self.load_member(m, at);
            }
            Prepared::Pattern(_) => unreachable!("compound assignment to a pattern"),
        }
        Ok(())
    }

    /// Assign `value` to a for-in/of head target or a destructuring target.
    pub(crate) fn assign_to_target(&mut self, t: &'a AssignmentTarget<'a>, value: Register) -> Gen {
        let m = self.mark();
        let p = self.prepare_target(t)?;
        self.b.ldar(value);
        self.put_prepared(&p, t.span().start, false)?;
        self.release(m);
        Ok(())
    }

    fn assignment(&mut self, a: &'a AssignmentExpression<'a>, keep: bool) -> Gen {
        let m = self.mark();
        let at = a.left.span().start;
        let name = match &a.left {
            // (`(f) = function () {}` gives no name: IsIdentifierRef of `(f)` is false)
            AssignmentTarget::AssignmentTargetIdentifier(id) if id.span.start == a.span.start => {
                Some(Name::Text(id.name.as_str()))
            }
            _ => None,
        };
        let key = a
            .left
            .as_simple_assignment_target()
            .and_then(key_once::computed_key);
        let target = self.prepare_target(&a.left)?;
        let target = if a.operator == AssignmentOperator::Assign && runs_no_code(&a.right) {
            target
        } else if a.operator == AssignmentOperator::Assign {
            let target = self.resolve_dynamic(target);
            // No name can come or go while a value that runs no code runs: `StaGlobal`, which
            // resolves at the store, gives the same result (lookup.rs module doc). The VM gives
            // `StaGlobal` the strictness of the function, so the function must be strict too
            // (a class computed key in sloppy code is strict code in a sloppy function).
            let strict_global = self.info.strict
                && matches!(&target, Prepared::Binding(r)
                    if matches!(r.resolution, Resolution::Global) && self.strict_at(r));
            if strict_global && self.primitive_without_code(&a.right)? {
                target
            } else {
                self.resolve_unresolvable(target)
            }
        } else {
            self.resolve_dynamic(target)
        };
        match a.operator {
            AssignmentOperator::Assign => {
                self.named_value(&a.right, name)?;
                self.put_prepared(&target, at, keep)?;
            }
            AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalNullish => {
                let end = self.b.new_label();
                self.get_prepared(&target, at, key)?;
                match a.operator {
                    AssignmentOperator::LogicalOr => {
                        self.b.jump_if_to_boolean_true(end);
                    }
                    AssignmentOperator::LogicalAnd => {
                        self.b.jump_if_to_boolean_false(end);
                    }
                    _ => {
                        let assign = self.b.new_label();
                        self.b.jump_if_undefined_or_null(assign);
                        self.b.jump(end);
                        self.b.bind(assign);
                    }
                }
                self.named_value(&a.right, name)?;
                self.put_prepared(&target, at, keep)?;
                self.b.bind(end);
            }
            op => {
                let Some(bin) = op.to_binary_operator() else {
                    return Err(super::internal(format!("assignment {op:?}")));
                };
                let arith = arith_of(bin).expect("compound assignment is arithmetic");
                self.get_prepared(&target, at, key)?;
                if let Some(imm) = smi_operand(arith, &a.right) {
                    self.expr_pos(a.span.start);
                    self.emit_arith_smi(arith, imm);
                } else {
                    let old = self.temp();
                    self.b.star(old);
                    self.expr(&a.right)?;
                    self.expr_pos(a.span.start);
                    self.emit_arith(arith, old);
                }
                self.put_prepared(&target, at, keep)?;
            }
        }
        self.release(m);
        Ok(())
    }

    fn update(&mut self, u: &'a UpdateExpression<'a>, keep: bool) -> Gen {
        let m = self.mark();
        let at = u.argument.span().start;
        let target = self.prepare_simple(&u.argument)?;
        let target = self.resolve_dynamic(target);
        self.get_prepared(&target, at, key_once::computed_key(&u.argument))?;
        let s = self.slot(FeedbackSlotKind::BinaryOp);
        let old = (keep && !u.prefix).then(|| {
            let r = self.temp();
            self.b.to_numeric(s).star(r);
            r
        });
        self.expr_pos(u.span.start);
        match u.operator {
            UpdateOperator::Increment => self.b.inc(s),
            UpdateOperator::Decrement => self.b.dec(s),
        };
        self.put_prepared(&target, at, keep && u.prefix)?;
        if let Some(r) = old {
            self.b.ldar(r);
        }
        self.release(m);
        Ok(())
    }
}

/// `typeof x` and a string literal: `x`, and the type that the literal names.
fn typeof_test<'a>(
    left: &'a Expression<'a>,
    right: &Expression<'_>,
) -> Option<(&'a Expression<'a>, TypeOfLiteral)> {
    let (Expression::UnaryExpression(u), Expression::StringLiteral(s)) =
        (left.without_parentheses(), right.without_parentheses())
    else {
        return None;
    };
    let literal = match s.value.as_str() {
        Some("number") => TypeOfLiteral::Number,
        Some("string") => TypeOfLiteral::String,
        Some("symbol") => TypeOfLiteral::Symbol,
        Some("boolean") => TypeOfLiteral::Boolean,
        Some("bigint") => TypeOfLiteral::BigInt,
        Some("undefined") => TypeOfLiteral::Undefined,
        Some("function") => TypeOfLiteral::Function,
        Some("object") => TypeOfLiteral::Object,
        _ => TypeOfLiteral::Other,
    };
    (u.operator == UnaryOperator::Typeof).then_some((&u.argument, literal))
}

/// The source offset reported for a call: the property name of a method call, else the call.
fn call_position(c: &CallExpression<'_>) -> u32 {
    match c.callee.without_parentheses() {
        Expression::StaticMemberExpression(s) => s.property.span.start,
        _ => c.span.start,
    }
}
