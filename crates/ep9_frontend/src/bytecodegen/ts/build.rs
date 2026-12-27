//! The nodes that the lowering makes. Each has the span of a TypeScript node of the source, so a
//! position is always a place in the file (H03: the keys of the hints need real spans too).

use oxc_allocator::{Allocator, ArenaBox, ArenaVec};
use oxc_ast::ast::{
    Argument, AssignmentOperator, AssignmentTarget, BindingIdentifier, BindingPattern, Directive,
    Expression, FormalParameter, FormalParameterKind, FormalParameters, Function, FunctionBody,
    FunctionType, IdentifierName, IdentifierReference, LogicalOperator, NodeIdCounter, Statement,
    StaticMemberExpression, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
};
use oxc_ast::builder::AstBuilder;
use oxc_span::Span;

/// The maker of the nodes: the arena of the AST, and the counter of its node ids.
#[derive(Clone, Copy)]
pub(super) struct Build<'a> {
    pub(super) arena: &'a Allocator,
    pub(super) ids: NodeIdCounter<'a>,
}

/// A place with no length at the start of `span`.
pub(super) const fn before(span: Span) -> Span {
    Span::new(span.start, span.start)
}

/// A place with no length at the end of `span`.
pub(super) const fn after(span: Span) -> Span {
    Span::new(span.end, span.end)
}

impl<'a> Build<'a> {
    pub(super) fn ast(self) -> AstBuilder<'a> {
        AstBuilder::from_counter(self.arena, self.ids)
    }

    pub(super) fn vec<T, const N: usize>(self, items: [T; N]) -> ArenaVec<'a, T> {
        ArenaVec::from_array_in(items, &self.arena)
    }

    pub(super) fn boxed<T>(self, value: T) -> ArenaBox<'a, T> {
        ArenaBox::new_in(value, &self.arena)
    }

    pub(super) fn text(self, text: &str) -> &'a str {
        self.arena.alloc_str(text)
    }

    pub(super) fn ident(self, span: Span, name: &'a str) -> Expression<'a> {
        Expression::new_identifier(span, name, &self.ast())
    }

    /// `object.name`.
    pub(super) fn member(
        self,
        span: Span,
        object: Expression<'a>,
        name: &'a str,
    ) -> Expression<'a> {
        Expression::StaticMemberExpression(self.member_box(span, object, name))
    }

    pub(super) fn member_box(
        self,
        span: Span,
        object: Expression<'a>,
        name: &'a str,
    ) -> ArenaBox<'a, StaticMemberExpression<'a>> {
        let ast = self.ast();
        let property = IdentifierName::new(span, name, &ast);
        StaticMemberExpression::boxed(span, object, property, false, &ast)
    }

    /// `holder.name`, both at `span`.
    pub(super) fn read(self, span: Span, holder: &'a str, name: &'a str) -> Expression<'a> {
        self.member(span, self.ident(span, holder), name)
    }

    /// `holder.name` as the target of an assignment.
    pub(super) fn target(self, span: Span, holder: &'a str, name: &'a str) -> AssignmentTarget<'a> {
        let object = self.ident(span, holder);
        AssignmentTarget::StaticMemberExpression(self.member_box(span, object, name))
    }

    pub(super) fn assign(
        self,
        span: Span,
        target: AssignmentTarget<'a>,
        value: Expression<'a>,
    ) -> Expression<'a> {
        let operator = AssignmentOperator::Assign;
        Expression::new_assignment_expression(span, operator, target, value, &self.ast())
    }

    pub(super) fn statement(self, span: Span, expression: Expression<'a>) -> Statement<'a> {
        Statement::new_expression_statement(span, expression, &self.ast())
    }

    pub(super) fn call(
        self,
        span: Span,
        callee: Expression<'a>,
        argument: Option<Expression<'a>>,
    ) -> Expression<'a> {
        let ast = self.ast();
        let mut arguments = ArenaVec::new_in(&ast);
        arguments.extend(argument.map(Argument::from));
        Expression::new_call_expression(span, callee, None, arguments, false, &ast)
    }

    /// `kind id = init`.
    pub(super) fn declaration(
        self,
        span: Span,
        kind: VariableDeclarationKind,
        id: BindingIdentifier<'a>,
        init: Option<Expression<'a>>,
    ) -> ArenaBox<'a, VariableDeclaration<'a>> {
        let ast = self.ast();
        let id = BindingPattern::BindingIdentifier(self.boxed(id));
        let declarator = VariableDeclarator::new(span, id, None, init, false, &ast);
        VariableDeclaration::boxed(span, kind, self.vec([declarator]), false, &ast)
    }

    /// `(function (param) { directives; body })(argument)`: the scope of an enum or a namespace.
    pub(super) fn scope_call(
        self,
        parts: ScopeCall<'a>,
        directives: ArenaVec<'a, Directive<'a>>,
        body: ArenaVec<'a, Statement<'a>>,
        argument: Expression<'a>,
    ) -> Expression<'a> {
        let ast = self.ast();
        let ScopeCall { span, id, param } = parts;
        let at = after(id);
        let pattern = BindingPattern::new_binding_identifier(at, param, &ast);
        let param = FormalParameter::new(
            at,
            ArenaVec::new_in(&ast),
            pattern,
            None,
            None,
            false,
            None,
            false,
            false,
            &ast,
        );
        let params = FormalParameters::boxed(
            at,
            FormalParameterKind::FormalParameter,
            self.vec([param]),
            None,
            &ast,
        );
        let body = FunctionBody::boxed(span, directives, body, &ast);
        let function = Function::boxed(
            span,
            FunctionType::FunctionExpression,
            None,
            false,
            false,
            false,
            None,
            None,
            params,
            None,
            Some(body),
            &ast,
        );
        self.call(
            span,
            Expression::FunctionExpression(function),
            Some(argument),
        )
    }

    /// `name || (name = {})`, or `holder.name || (holder.name = {})`.
    pub(super) fn or_new_object(
        self,
        span: Span,
        holder: Option<&'a str>,
        name: &'a str,
    ) -> Expression<'a> {
        let ast = self.ast();
        let empty = Expression::new_object_expression(span, ArenaVec::new_in(&ast), &ast);
        let (value, target) = match holder {
            Some(holder) => (
                self.read(span, holder, name),
                self.target(span, holder, name),
            ),
            None => {
                let target = IdentifierReference::boxed(span, name, &ast);
                (
                    self.ident(span, name),
                    AssignmentTarget::AssignmentTargetIdentifier(target),
                )
            }
        };
        let make = self.assign(span, target, empty);
        Expression::new_logical_expression(span, value, LogicalOperator::Or, make, &ast)
    }
}

/// What a scope function gets from its declaration.
#[derive(Clone, Copy)]
pub(super) struct ScopeCall<'a> {
    /// The declaration.
    pub(super) span: Span,
    /// Its name. The parameter stands at the end of it.
    pub(super) id: Span,
    /// The name of the parameter.
    pub(super) param: &'a str,
}
