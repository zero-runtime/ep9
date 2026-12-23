//! ToPropertyKey once for a computed member target that is read and then written: `o[k] op= v`,
//! `o[k] &&= v` (and `||=`, `??=`), `o[k]++` and the other update forms. GetValue converts the
//! key and keeps the result in the reference (ECMA-262 §6.2.5.5 GetValue step 3.c), so the
//! PutValue that follows uses that key and does not convert it again. An object key runs its
//! `toString` (or `valueOf`, or `@@toPrimitive`) once (test262 S11.13.2_A7.*_T4,
//! S11.3.1_A6_T3 and the other update forms, staging/sm `property-reference-self-assignment.js`).
//!
//! `GetKeyedProperty` and `SetKeyedProperty` each convert the key they get. So the key is
//! converted before the read, and only when it is an object (ToPropertyKey of a primitive runs
//! no code, so a Smi key stays a Smi and keeps the fast element paths). A null or undefined
//! base throws first (GetValue step 3.a, ToObject), with no conversion:
//!
//! ```text
//!           Ldar r_key; JumpIfJSReceiver L_object; Jump L_done
//! L_object: Ldar r_obj; JumpIfUndefinedOrNull L_done
//!           Ldar r_key; ToName; Star r_key
//! L_done:   ... GetKeyedProperty r_obj ... SetKeyedProperty r_obj, r_key
//! ```
//!
//! The check is left out when the key is never an object:
//!
//! | Key | Why |
//! |---|---|
//! | [`always_primitive`]: a literal (not a regular expression), a template, a unary, update or binary operator, an arithmetic compound assignment, and `,` `?:` `&&` `\|\|` `??` `=` of such parts | the value of the operator is a primitive |
//! | a `var`, `let` or `const` in a register that this function sets only to such values, and that does not start with a value: not a body `var` that starts with its parameter's value (split scope, `Binding::init_from`), not `var arguments` (the arguments object) | a register local has no closure, no eval and no `with` that could write it ([`BindingLocation::Register`]) |
//!
//! The second form needs a scan of the function: every write of the name ([`ObjectNames`]). It
//! runs once per function, at the first target that needs it. The scan works on names, not on
//! bindings: a name that any write in the function (or in a class body or default value in it)
//! may set to an object counts for every binding of that name. That misses some keys, never the
//! reverse. It does not enter nested functions, because they cannot write a register local.
//!
//! JSC converts the key with `op_to_property_key_or_number` after a RequireObjectCoercible;
//! SpiderMonkey with `JSOp::ToPropertyKey`. V8 (node v26.14.0) converts twice.
//!
//! The same scan tells [`FnGen::primitive_without_code`] that a value runs no JS code (an
//! operator on such register locals and literals), for the strict store to a name that no
//! scope declares (`lookup.rs` `resolve_unresolvable`).
//!
//! Callers: `expr.rs` (`get_prepared`, for `assignment` and `update`; `assignment`).

use std::collections::HashSet;

use ep9_bytecode::Register;
use ep9_bytecode::intern::HashKeys;
use oxc_ast::ast::{
    ArrowFunctionExpression, AssignmentExpression, AssignmentOperator, AssignmentTarget,
    BinaryOperator, BindingPattern, CatchParameter, Class, Expression, ForInStatement,
    ForOfStatement, ForStatementLeft, Function, IdentifierReference, MemberExpression, Program,
    SimpleAssignmentTarget, UnaryOperator, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;

use super::func::FnGen;
use crate::scope::{BindingKind, BindingLocation, Resolution};

/// The AST of the function being generated, for the scan.
#[derive(Clone, Copy)]
pub(crate) enum KeyRoot<'a> {
    /// No scan: every key that is not [`always_primitive`] gets the check.
    None,
    /// Function 0 of a script, a module or eval code.
    Program(&'a Program<'a>),
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
    /// A synthetic function of a class (default constructor, member initializers).
    Class(&'a Class<'a>),
}

/// The value of `e` is never an object, so ToPropertyKey of it runs no code.
pub(crate) fn always_primitive(e: &Expression<'_>) -> bool {
    match e {
        Expression::NumericLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::UnaryExpression(_)
        | Expression::UpdateExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::PrivateInExpression(_) => true,
        Expression::ParenthesizedExpression(p) => always_primitive(&p.expression),
        Expression::SequenceExpression(s) => s.expressions.last().is_some_and(always_primitive),
        Expression::ConditionalExpression(c) => {
            always_primitive(&c.consequent) && always_primitive(&c.alternate)
        }
        Expression::LogicalExpression(l) => always_primitive(&l.left) && always_primitive(&l.right),
        Expression::AssignmentExpression(a) => match a.operator {
            AssignmentOperator::Assign => always_primitive(&a.right),
            // The old value may be the result.
            AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalNullish => false,
            // ApplyStringOrNumericBinaryOperator gives a Number, a BigInt or a String.
            _ => true,
        },
        _ => false,
    }
}

/// The key expression of a computed member target `o[k]` (not `super[k]`: its reference
/// converts the key in `get_prepared`, expr.rs).
pub(crate) fn computed_key<'a>(t: &'a SimpleAssignmentTarget<'a>) -> Option<&'a Expression<'a>> {
    let m = match t {
        SimpleAssignmentTarget::TSAsExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSSatisfiesExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSNonNullExpression(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        SimpleAssignmentTarget::TSTypeAssertion(e) => {
            e.expression.without_parentheses().as_member_expression()?
        }
        other => other.as_member_expression()?,
    };
    match m {
        MemberExpression::ComputedMemberExpression(c)
            if !matches!(c.object, Expression::Super(_)) =>
        {
            Some(&c.expression)
        }
        _ => None,
    }
}

impl<'a> FnGen<'a, '_> {
    /// GetValue's key conversion for a computed member target read before a write (module
    /// doc): converts the key in `key` once if it is an object and `obj` is not null or
    /// undefined. `key_expr` is the source of `key`.
    pub(crate) fn key_once(&mut self, obj: Register, key: Register, key_expr: &'a Expression<'a>) {
        if !self.key_may_be_object(key_expr) {
            return;
        }
        let (object, done) = (self.b.new_label(), self.b.new_label());
        self.b.ldar(key);
        self.b.jump_if_js_receiver(object);
        self.b.jump(done);
        self.b.bind(object);
        self.b.ldar(obj);
        self.b.jump_if_undefined_or_null(done);
        self.b.ldar(key);
        self.expr_pos(key_expr.span().start);
        self.b.to_name();
        self.b.star(key);
        self.b.bind(done);
    }

    /// Evaluating `e` runs no JS code and gives a primitive: a number, string, boolean, null or
    /// BigInt literal, a register local that is never an object (the second row of the module
    /// doc table), and the template, unary (not `delete`), binary (not `in`, `instanceof`),
    /// logical, conditional and `,` forms of such parts. These operators run no code on
    /// primitives (ToPrimitive of a primitive is the value; a Symbol or a BigInt mix throws, and
    /// then nothing is stored). So no binding can come or go while `e` runs.
    pub(crate) fn primitive_without_code(&mut self, e: &'a Expression<'a>) -> bool {
        match e {
            Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_) => true,
            Expression::Identifier(_) => !self.key_may_be_object(e),
            Expression::ParenthesizedExpression(p) => self.primitive_without_code(&p.expression),
            Expression::TemplateLiteral(t) => {
                t.expressions.iter().all(|x| self.primitive_without_code(x))
            }
            Expression::UnaryExpression(u) => {
                u.operator != UnaryOperator::Delete && self.primitive_without_code(&u.argument)
            }
            Expression::BinaryExpression(b) => {
                !matches!(b.operator, BinaryOperator::In | BinaryOperator::Instanceof)
                    && self.primitive_without_code(&b.left)
                    && self.primitive_without_code(&b.right)
            }
            Expression::LogicalExpression(l) => {
                self.primitive_without_code(&l.left) && self.primitive_without_code(&l.right)
            }
            Expression::ConditionalExpression(c) => {
                self.primitive_without_code(&c.test)
                    && self.primitive_without_code(&c.consequent)
                    && self.primitive_without_code(&c.alternate)
            }
            Expression::SequenceExpression(q) => {
                q.expressions.iter().all(|x| self.primitive_without_code(x))
            }
            _ => false,
        }
    }

    /// `false` if the value of `e` is never an object (module doc table).
    fn key_may_be_object(&mut self, e: &'a Expression<'a>) -> bool {
        if always_primitive(e) {
            return false;
        }
        let Expression::Identifier(id) = e.without_parentheses() else {
            return true;
        };
        let Some(r) = id.reference_id.get().and_then(|i| self.sa.reference(i)) else {
            return true;
        };
        let Resolution::Binding { binding, .. } = r.resolution else {
            return true;
        };
        let b = self.binding(binding);
        if !matches!(b.location, BindingLocation::Register(_))
            || !matches!(
                b.kind,
                BindingKind::Var | BindingKind::Let | BindingKind::Const
            )
            // FunctionDeclarationInstantiation sets these, not a write in the AST: a body `var`
            // of a split scope starts with its parameter's value (or the arguments object), and
            // `var arguments` of a simple parameter list is the arguments object.
            || b.init_from.is_some()
            || self.info.arguments == Some(binding)
        {
            return true;
        }
        let sa = self.sa;
        let name = sa.name(b.name);
        if self.object_names.is_none() {
            self.object_names = Some(ObjectNames::scan(self.key_root));
        }
        self.object_names
            .as_ref()
            .is_none_or(|n| n.all || n.names.contains(name))
    }
}

/// The names that some write in a function may set to an object (module doc).
pub(crate) struct ObjectNames<'a> {
    /// No AST to scan: every name.
    all: bool,
    names: HashSet<&'a str, HashKeys>,
}

impl<'a> ObjectNames<'a> {
    fn scan(root: KeyRoot<'a>) -> Self {
        let mut s = Self {
            all: false,
            names: HashSet::default(),
        };
        match root {
            KeyRoot::None => s.all = true,
            KeyRoot::Program(p) => walk::walk_program(&mut s, p),
            KeyRoot::Function(f) => {
                walk::walk_formal_parameters(&mut s, &f.params);
                if let Some(body) = &f.body {
                    walk::walk_function_body(&mut s, body);
                }
            }
            KeyRoot::Arrow(f) => {
                walk::walk_formal_parameters(&mut s, &f.params);
                walk::walk_arrow_function_body(&mut s, &f.body);
            }
            KeyRoot::Class(c) => walk::walk_class(&mut s, c),
        }
        s
    }

    /// Every name bound or written inside `f` (a pattern or a target).
    fn all_in(&mut self, f: impl FnOnce(&mut NamesIn<'a, '_>)) {
        f(&mut NamesIn(&mut self.names));
    }
}

impl<'a> Visit<'a> for ObjectNames<'a> {
    /// A function declaration binds a function. A nested function cannot write a register
    /// local of this one, so its body is not scanned.
    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        if let Some(id) = &it.id {
            self.names.insert(id.name.as_str());
        }
    }

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(id) = &it.id {
            self.names.insert(id.name.as_str());
        }
        walk::walk_class(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        match &it.id {
            BindingPattern::BindingIdentifier(id) => {
                // No initializer: undefined, or a for-in key (a for-of head is marked below).
                if it.init.as_ref().is_some_and(|e| !always_primitive(e)) {
                    self.names.insert(id.name.as_str());
                }
            }
            pattern => self.all_in(|n| n.visit_binding_pattern(pattern)),
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if !always_primitive(&it.right)
                    && matches!(
                        it.operator,
                        AssignmentOperator::Assign
                            | AssignmentOperator::LogicalOr
                            | AssignmentOperator::LogicalAnd
                            | AssignmentOperator::LogicalNullish
                    )
                {
                    self.names.insert(id.name.as_str());
                }
            }
            target if target.as_member_expression().is_some() => {}
            target => self.all_in(|n| n.visit_assignment_target(target)),
        }
        walk::walk_assignment_expression(self, it);
    }

    /// For-of values can be anything.
    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.head(&it.left, true);
        walk::walk_for_of_statement(self, it);
    }

    /// For-in keys are strings; a pattern head reads properties of them.
    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.head(&it.left, false);
        walk::walk_for_in_statement(self, it);
    }

    fn visit_catch_parameter(&mut self, it: &CatchParameter<'a>) {
        self.all_in(|n| n.visit_binding_pattern(&it.pattern));
        walk::walk_catch_parameter(self, it);
    }
}

impl<'a> ObjectNames<'a> {
    /// A for-in or for-of head: every name for for-of; for for-in only the names of a pattern.
    fn head(&mut self, left: &ForStatementLeft<'a>, any: bool) {
        if let ForStatementLeft::VariableDeclaration(d) = left {
            for decl in &d.declarations {
                if any || !matches!(decl.id, BindingPattern::BindingIdentifier(_)) {
                    self.all_in(|n| n.visit_binding_pattern(&decl.id));
                }
            }
        } else if let Some(target) = left.as_assignment_target()
            && (any || !matches!(target, AssignmentTarget::AssignmentTargetIdentifier(_)))
        {
            self.all_in(|n| n.visit_assignment_target(target));
        }
    }
}

/// Collects every identifier of a pattern or target, read or bound (a default value's names
/// too: more names, never fewer).
struct NamesIn<'a, 'n>(&'n mut HashSet<&'a str, HashKeys>);

impl<'a> Visit<'a> for NamesIn<'a, '_> {
    /// As in [`ObjectNames`]: a nested function cannot write a register local of this one. A
    /// skeleton has blanks in its place, and gives the same unit only if no scan looks there.
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
        self.0.insert(it.name.as_str());
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0.insert(it.name.as_str());
    }
}
