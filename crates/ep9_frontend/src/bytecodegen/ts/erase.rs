//! Step 1: one walk over the AST of the parser. It takes out everything that has no meaning at run
//! time, notes the same places of the text ([`Cuts`]), and lowers what one class or one enum needs.
//! It is the walk of depth guard layer 2 too (`depth.rs`): the same unit, cap and gated points, over
//! the part of the AST that stays, so a TypeScript text costs no more walks than a JavaScript text.
//! No walk goes into a type.
//!
//! The rule for imports and exports is that of `verbatimModuleSyntax`, as in node: only what the
//! text marks with `type` goes. An import that no value uses stays, because one file alone does not
//! tell whether it is a type (`isolatedModules`).

use std::borrow::Cow;
use std::collections::HashMap;

use oxc_allocator::{ArenaBox, ArenaVec, TakeIn};
use oxc_ast::ast::{
    AccessorProperty, ArrowFunctionExpression, AssignmentTarget, BindingIdentifier, BindingPattern,
    CallExpression, CatchParameter, ChainElement, Class, Declaration, Decorator, Directive,
    ExportDefaultDeclarationKind, ExportSpecifier, Expression, ExpressionStatement,
    FormalParameter, FormalParameterRest, Function, FunctionBody, ImportDeclarationSpecifier,
    ImportOrExportKind, MethodDefinition, NewExpression, Program, PropertyDefinition,
    ReturnStatement, SimpleAssignmentTarget, Statement, StringLiteral, TSEnumDeclaration,
    TSEnumMember, TSImportEqualsDeclaration, TSModuleBlock, TSModuleReference,
    TSNamespaceDeclarationBody, TSTypeName, TSTypeParameterDeclaration,
    TSTypeParameterInstantiation, TaggedTemplateExpression, ThrowStatement, UnaryExpression,
    UnaryOperator, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
    YieldExpression,
};
use oxc_ast::ast_kind::AstType;
use oxc_ast_visit::{VisitJsMut, walk_js_mut};
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, GetSpanMut, Span};

use super::build::{Build, before};
use super::class::ClassPlan;
use super::enums::Enums;
use super::text::{Cuts, after_char, has_line, next_token, starts_with_word, word_end};
use crate::l1;

/// An early error of the lowering.
pub(super) struct Refused {
    pub(super) message: Cow<'static, str>,
    pub(super) span: Span,
}

/// Which statements a list can hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The top level of a module: imports and exports.
    Module,
    /// The body of a namespace: `export` before a declaration.
    Namespace,
    /// Any other list, and all of a CommonJS module or a script.
    Inner,
}

/// The form of the text.
#[derive(Clone, Copy)]
pub(super) struct How {
    pub(super) module: bool,
    /// The text of a CommonJS module in its wrapper function.
    pub(super) wrapped: bool,
    /// `useDefineForClassFields`.
    pub(super) define: bool,
    /// The deepest AST.
    pub(super) cap: u32,
}

/// What can stand in front of an expression that has lost a type ([`Eraser::hold`]).
#[derive(Clone, Copy)]
enum Hold {
    /// `0,` before a whole statement or an operand of `return` and `throw`.
    Comma,
    /// `0?0:` or `0||` before an expression with no comma in it.
    Operand,
    /// `0?0:` before an arrow function: no other operator can stand there.
    Arrow,
}

/// The depth of the body of the wrapper function: program, statement, parenthesis, function, body.
const WRAPPED_TOP: u32 = 5;

pub(super) struct Eraser<'a> {
    pub(super) b: Build<'a>,
    pub(super) source: &'a str,
    pub(super) cuts: Cuts,
    /// The starts that a type had: a node that started there starts now after the type.
    moved: HashMap<u32, u32>,
    /// The end of the last expression that a type followed: with the type, and without it. The nodes
    /// around it that end there are next on the way out of the walk.
    end: (u32, u32),
    /// The first error in walk order.
    pub(super) error: Option<Refused>,
    place: Place,
    /// The depth of the top level of the file.
    top: u32,
    /// `useDefineForClassFields`.
    pub(super) define: bool,
    pub(super) class: ClassPlan,
    /// The `super()` calls so far.
    pub(super) supers: u32,
    /// The walk is in the body of a namespace or in an initializer of an enum, and in no function
    /// in it.
    no_yield: bool,
    /// The next function is the wrapper function of a CommonJS module.
    wrapper: bool,
    /// The walk is in a function of the file.
    in_function: bool,
    in_namespace: bool,
    /// The end of the last directive of the body whose statements come next.
    directives_end: Option<u32>,
    /// The next statement is in a list, not the body of an `if`, a loop or a label.
    in_list: bool,
    pub(super) enums: Enums<'a>,
    /// Step 2 has work: namespaces, or enums that need the scopes of the program.
    pub(super) names: bool,
    /// A part of the AST got deeper than the walk measured it.
    pub(super) deeper: bool,

    // Layer 2.
    depth: u32,
    max: u32,
    cap: u32,
    /// The start of the node of the last [`VisitJsMut::visit_span`].
    at: u32,
    /// Read the stack at the depth steps (`l1.rs`: a thread smaller than the budget).
    guarded: bool,
    pub(super) stop: Option<Stop>,
}

/// The walk stopped at a depth limit.
#[derive(Clone, Copy)]
pub(super) struct Stop {
    pub(super) at: u32,
    /// The stack, not the cap.
    pub(super) stack: bool,
}

/// The value `export` or `import` that no place but the top level of a module can have.
const IMPORT_OUTSIDE: &str = "Cannot use import statement outside a module";
const EXPORT_OUTSIDE: &str = "Unexpected token 'export'";
const IN_NAMESPACE: &str = "ESM-style module declarations are not permitted in a namespace";
const DECORATORS: &str =
    "Decorators are not supported yet: ep9 cannot run this file without a build step";
const PROPERTY_OUTSIDE: &str =
    "A parameter property is only allowed in a constructor implementation";

impl<'a> Eraser<'a> {
    pub(super) fn new(b: Build<'a>, source: &'a str, how: How) -> Self {
        let How {
            module,
            wrapped,
            define,
            cap,
        } = how;
        Self {
            b,
            source,
            top: if wrapped { WRAPPED_TOP } else { 1 },
            cuts: Cuts::default(),
            moved: HashMap::new(),
            end: (0, 0),
            error: None,
            place: if module { Place::Module } else { Place::Inner },
            define,
            class: ClassPlan::default(),
            supers: 0,
            no_yield: false,
            wrapper: wrapped,
            in_function: false,
            in_namespace: false,
            directives_end: None,
            in_list: false,
            enums: Enums::default(),
            names: false,
            deeper: false,
            depth: 0,
            max: 0,
            cap,
            at: 0,
            guarded: !l1::passes_fit(cap.saturating_add(1)),
            stop: None,
        }
    }

    /// The depth of the AST, as layer 2 counts it.
    pub(super) fn measured(&self) -> u32 {
        self.max
    }

    pub(super) fn fail(&mut self, span: Span, message: impl Into<Cow<'static, str>>) {
        if self.error.is_none() {
            let message = message.into();
            self.error = Some(Refused { message, span });
        }
    }

    /// T6. The rest of the program has no meaning after it.
    #[cold]
    pub(super) fn refuse_decorator(&mut self, span: Span) {
        self.fail(span, DECORATORS);
    }

    #[cold]
    #[inline(never)]
    fn too_deep(&mut self, stack: bool) {
        self.cap = 0;
        self.stop.get_or_insert(Stop { at: self.at, stack });
    }

    // ---- The text ----

    /// The strings that stand first in a body after the walk are directives, as in the text without
    /// types: what stood in front of them went (`type A = 1; "use strict"`), or their own type did
    /// (`"use strict" as string`). The parser leaves no such string in the list.
    #[inline]
    fn directives(
        &mut self,
        directives: &mut ArenaVec<'a, Directive<'a>>,
        list: &mut ArenaVec<'a, Statement<'a>>,
    ) {
        if list.first().and_then(bare_text).is_some() {
            self.make_directives(directives, list);
        }
    }

    #[cold]
    #[inline(never)]
    fn make_directives(
        &mut self,
        directives: &mut ArenaVec<'a, Directive<'a>>,
        list: &mut ArenaVec<'a, Statement<'a>>,
    ) {
        let ast = self.b.ast();
        let mut count = 0;
        for (it, text) in list.iter().map_while(bare_text) {
            let raw = self
                .source
                .get(text.span.start as usize + 1..text.span.end as usize - 1);
            let value = StringLiteral::new(text.span, text.value, text.raw, &ast);
            let directive = Directive::new(it.span, value, raw.unwrap_or_default(), &ast);
            directives.push(directive);
            count += 1;
        }
        list.drain(..count);
    }

    /// The start of a node around a type that was its first token. (At most two steps: one of
    /// [`Eraser::unwrap`], one of the type parameters of an arrow function.)
    #[cold]
    #[inline(never)]
    fn move_start(&self, span: &mut Span) {
        while let Some(&to) = self.moved.get(&span.start) {
            span.start = to;
        }
    }

    /// The one byte `byte` at the first token from `from` on.
    fn cut_byte(&mut self, from: u32, byte: u8) {
        let at = next_token(self.source, from);
        if self.source.as_bytes().get(at as usize) == Some(&byte) {
            self.cuts.cut(at, at + 1);
        }
    }

    /// The `?` or `!` after a property key that ends at `end`.
    pub(super) fn cut_key_mark(&mut self, end: u32, computed: bool, byte: u8) {
        let mut from = end;
        if computed {
            let at = next_token(self.source, end);
            if self.source.as_bytes().get(at as usize) == Some(&b']') {
                from = at + 1;
            }
        }
        self.cut_byte(from, byte);
    }

    /// The words that only TypeScript knows, in front of a class, a class element or a parameter
    /// whose name starts at `end`. The result is the first token that stays.
    pub(super) fn cut_modifiers(&mut self, start: u32, end: u32) -> u32 {
        let mut at = next_token(self.source, start);
        let mut first = at;
        while at < end {
            // `*` and `[` are no words. (A decorator is not here: the class refused it.)
            let word = word_end(self.source, at);
            if matches!(
                &self.source[at as usize..word as usize],
                "public"
                    | "private"
                    | "protected"
                    | "readonly"
                    | "override"
                    | "declare"
                    | "abstract"
            ) {
                self.cuts.cut(at, word);
                if first == at {
                    first = next_token(self.source, word);
                }
            }
            at = next_token(self.source, word.max(after_char(self.source, at)));
        }
        first
    }

    /// `<T, U>` of a declaration.
    #[inline]
    fn type_parameters(
        &mut self,
        it: &mut Option<ArenaBox<'a, TSTypeParameterDeclaration<'a>>>,
    ) -> bool {
        match it.take() {
            Some(list) => {
                self.cuts.cut(list.span.start, list.span.end);
                true
            }
            None => false,
        }
    }

    /// `<T, U>` of a use.
    #[inline]
    pub(super) fn type_arguments(
        &mut self,
        it: &mut Option<ArenaBox<'a, TSTypeParameterInstantiation<'a>>>,
    ) {
        if let Some(list) = it.take() {
            self.cuts.cut(list.span.start, list.span.end);
        }
    }

    /// `return`, `throw` or `yield` in front of an operand that started at `from`, with a type that
    /// went: a line terminator in the type would end the statement now. So `return <T>` + a line + `x`
    /// is `return 0,` + a line + `x`.
    #[inline]
    fn hold_line(&mut self, from: u32, to: u32, hold: Hold) {
        if from < to && has_line(self.source, from, to) {
            self.hold(from, to, hold);
        }
    }

    /// The type from `from` to `to` was the start of an expression, and white space in its place would
    /// be another program. So an operator that gives the expression stands there, in the first form of
    /// `hold` that has room. (None has room in `=><T>{}`, if `T` is one letter that is not ASCII or each
    /// byte of the type has a line of its own. Such a text stays white space.)
    #[cold]
    #[inline(never)]
    fn hold(&mut self, from: u32, to: u32, hold: Hold) {
        let forms: &[&[&str]] = match hold {
            Hold::Comma => &[&["0", ","]],
            Hold::Operand => &[&["0", "?", "0", ":"], &["0", "||"]],
            Hold::Arrow => &[&["0", "?", "0", ":"]],
        };
        let before = &self.source[..from as usize];
        // The spaces in front of the type have room too.
        for before in [before, before.trim_end_matches([' ', '\t'])] {
            // `return0` is another word than `return`.
            let word = before.ends_with(|c: char| c.is_ascii_alphanumeric());
            let space: &[&str] = if word { &[" "] } else { &[] };
            for form in forms {
                let tokens = [space, form].concat();
                let start = before.len() as u32;
                if self.cuts.write(self.source, start, to, &tokens) {
                    return;
                }
            }
        }
    }

    /// A statement with no meaning at run time. `last` is the end of the statement or the directive
    /// before it. Its first byte becomes `;` if the statements around it would grow together.
    fn erase_statement(&mut self, span: Span, last: Option<u32>) {
        self.cuts.cut(span.start, span.end);
        let bytes = self.source.as_bytes();
        if last.is_some_and(|end| bytes[end as usize - 1] != b';') {
            let next = next_token(self.source, span.end) as usize;
            // `<`: the type in front of `<T>(b)` goes too.
            if let Some(b'(' | b'[' | b'`' | b'+' | b'-' | b'/' | b'<') = bytes.get(next) {
                self.cuts.mark(span.start, b';');
            }
        }
    }

    // ---- Statements ----

    /// Every statement of `list` that TypeScript alone has, and every import and export. The bool:
    /// `list` has enums that this step lowers.
    #[inline(never)]
    fn lower_list(&mut self, list: &mut ArenaVec<'a, Statement<'a>>, place: Place) -> bool {
        let (mut last, mut enums) = (self.directives_end.take(), false);
        list.retain_mut(|statement| {
            let span = statement.span();
            let keep = self.lower_statement(statement, place);
            if keep {
                last = Some(span.end);
                enums |= enum_of(statement).is_some();
                return true;
            }
            self.erase_statement(span, last);
            place == Place::Namespace && self.keep_names(statement)
        });
        enums && self.read_enums(list)
    }

    /// False: `statement` has no meaning at run time.
    fn lower_statement(&mut self, statement: &mut Statement<'a>, place: Place) -> bool {
        let span = statement.span();
        match statement {
            Statement::ImportDeclaration(import) => {
                if import.import_kind == ImportOrExportKind::Type {
                    return false;
                }
                self.only_in_module(place, span, IMPORT_OUTSIDE);
                if let Some(names) = &mut import.specifiers {
                    self.erase_specifiers(names, |name| match name {
                        ImportDeclarationSpecifier::ImportSpecifier(name) => {
                            (name.span, name.import_kind)
                        }
                        other => (other.span(), ImportOrExportKind::Value),
                    });
                }
                true
            }
            Statement::ExportNamedDeclaration(export) => {
                if export.export_kind == ImportOrExportKind::Type {
                    return false;
                }
                self.only_in_module(place, span, EXPORT_OUTSIDE);
                self.erase_specifiers(&mut export.specifiers, export_kind);
                true
            }
            Statement::ExportFromDeclaration(export) => {
                if export.export_kind == ImportOrExportKind::Type {
                    return false;
                }
                self.only_in_module(place, span, EXPORT_OUTSIDE);
                self.erase_specifiers(&mut export.specifiers, export_kind);
                true
            }
            Statement::ExportAllDeclaration(export) => {
                if export.export_kind == ImportOrExportKind::Type {
                    return false;
                }
                self.only_in_module(place, span, EXPORT_OUTSIDE);
                true
            }
            Statement::ExportDefaultDeclaration(export) => {
                let erased = match &export.declaration {
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.body.is_none(),
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => c.declare,
                    _ => false,
                };
                if erased {
                    return false;
                }
                self.only_in_module(place, span, EXPORT_OUTSIDE);
                true
            }
            Statement::ExportDeclaration(export) => {
                if let Declaration::TSImportEqualsDeclaration(import) = &mut export.declaration {
                    if import.import_kind == ImportOrExportKind::Type {
                        return false;
                    }
                    let external = matches!(
                        import.module_reference,
                        TSModuleReference::ExternalModuleReference(_)
                    );
                    if external && place != Place::Namespace {
                        // `const x = exports.x = require("m")`, as node has it.
                        let value = self.module_reference(import);
                        let target = self.b.target(import.id.span, "exports", self.name(import));
                        let value = self.b.assign(span, target, value);
                        *statement =
                            Statement::VariableDeclaration(self.import_equals(import, value));
                        return true;
                    }
                    let value = self.module_reference(import);
                    export.declaration =
                        Declaration::VariableDeclaration(self.import_equals(import, value));
                } else if !self.keep_declaration(&export.declaration) {
                    return false;
                }
                if place == Place::Inner {
                    self.fail(span, EXPORT_OUTSIDE);
                }
                true
            }
            Statement::TSImportEqualsDeclaration(import) => {
                if import.import_kind == ImportOrExportKind::Type {
                    return false;
                }
                let value = self.module_reference(import);
                *statement = Statement::VariableDeclaration(self.import_equals(import, value));
                true
            }
            Statement::TSExportAssignment(export) => {
                let value = export.expression.take_in(&self.b.arena);
                let target = self.b.target(before(span), "module", "exports");
                *statement = self.b.statement(span, self.b.assign(span, target, value));
                true
            }
            Statement::TSNamespaceExportDeclaration(_) => false,
            _ => match statement.as_declaration() {
                Some(declaration) => self.keep_declaration(declaration),
                None => true,
            },
        }
    }

    /// Does a declaration, with or without `export` in front of it, have a meaning?
    fn keep_declaration(&mut self, declaration: &Declaration<'a>) -> bool {
        match declaration {
            Declaration::VariableDeclaration(it) => !it.declare,
            Declaration::FunctionDeclaration(it) => !it.declare && it.body.is_some(),
            Declaration::ClassDeclaration(it) => !it.declare,
            Declaration::TSEnumDeclaration(it) => !it.declare,
            Declaration::TSImportEqualsDeclaration(it) => {
                it.import_kind != ImportOrExportKind::Type
            }
            Declaration::TSNamespaceDeclaration(it) => {
                let keep = !it.declare && has_value(&it.body);
                self.names |= keep;
                keep
            }
            Declaration::TSTypeAliasDeclaration(_)
            | Declaration::TSInterfaceDeclaration(_)
            | Declaration::TSExternalModuleDeclaration(_)
            | Declaration::TSGlobalDeclaration(_) => false,
        }
    }

    /// `export declare let x: T` in a namespace has no value, but `x` is `N.x` (N1): only the names
    /// stay. A function or a class has no other place than its own binding.
    fn keep_names(&mut self, statement: &mut Statement<'a>) -> bool {
        let Statement::ExportDeclaration(export) = statement else {
            return false;
        };
        let ids = match &export.declaration {
            Declaration::VariableDeclaration(it) => {
                let patterns = it.declarations.iter().map(|it| &it.id);
                patterns
                    .flat_map(|id| id.get_binding_identifiers())
                    .collect()
            }
            Declaration::TSEnumDeclaration(it) => vec![&it.id],
            Declaration::TSNamespaceDeclaration(it) if it.declare => vec![&it.id],
            _ => return false,
        };
        let (span, ast) = (export.span, self.b.ast());
        let mut names = ArenaVec::new_in(&ast);
        for id in ids {
            let id = BindingIdentifier::new(id.span, id.name, &ast);
            let id = BindingPattern::BindingIdentifier(self.b.boxed(id));
            names.push(VariableDeclarator::new(span, id, None, None, false, &ast));
        }
        let kind = VariableDeclarationKind::Var;
        export.declaration = Declaration::VariableDeclaration(VariableDeclaration::boxed(
            span, kind, names, false, &ast,
        ));
        true
    }

    fn only_in_module(&mut self, place: Place, span: Span, message: &'static str) {
        match place {
            Place::Module => {}
            Place::Namespace => self.fail(span, IN_NAMESPACE),
            Place::Inner => self.fail(span, message),
        }
    }

    /// The names with `type` in front of them in the braces of an import or an export.
    fn erase_specifiers<T>(
        &mut self,
        names: &mut ArenaVec<'a, T>,
        kind: impl Fn(&T) -> (Span, ImportOrExportKind),
    ) {
        names.retain(|name| {
            let (span, kind) = kind(name);
            let keep = kind == ImportOrExportKind::Value;
            if !keep {
                self.cuts.cut(span.start, span.end);
                self.cut_byte(span.end, b',');
            }
            keep
        });
    }

    fn name(&self, import: &TSImportEqualsDeclaration<'a>) -> &'a str {
        import.id.name.as_str()
    }

    /// `const x = value` for `import x = value`.
    fn import_equals(
        &mut self,
        import: &mut TSImportEqualsDeclaration<'a>,
        value: Expression<'a>,
    ) -> ArenaBox<'a, VariableDeclaration<'a>> {
        let id = import.id.take_in(&self.b.arena);
        let kind = VariableDeclarationKind::Const;
        self.b.declaration(import.span, kind, id, Some(value))
    }

    /// `require("m")` or `a.b.c`.
    fn module_reference(&mut self, import: &mut TSImportEqualsDeclaration<'a>) -> Expression<'a> {
        match &mut import.module_reference {
            TSModuleReference::ExternalModuleReference(it) => {
                let text = it.expression.take_in(&self.b.arena);
                let text = Expression::StringLiteral(self.b.boxed(text));
                let require = self.b.ident(before(it.span), "require");
                self.b.call(it.span, require, Some(text))
            }
            TSModuleReference::IdentifierReference(it) => self.b.ident(it.span, it.name.as_str()),
            TSModuleReference::QualifiedName(it) => {
                // `a.b.c` has the depth of its dots, so this is a loop. The walk that follows
                // stops at the cap.
                let mut dots = vec![(it.span, it.right.name.as_str())];
                let mut left = &it.left;
                let mut value = loop {
                    match left {
                        TSTypeName::QualifiedName(it) => {
                            dots.push((it.span, it.right.name.as_str()));
                            left = &it.left;
                        }
                        TSTypeName::IdentifierReference(it) => {
                            // In parentheses it is no read of an enum (E8).
                            let id = self.b.ident(it.span, it.name.as_str());
                            let ast = self.b.ast();
                            break Expression::new_parenthesized_expression(it.span, id, &ast);
                        }
                        TSTypeName::ThisExpression(it) => {
                            break Expression::new_this_expression(it.span, &self.b.ast());
                        }
                    }
                };
                while let Some((span, name)) = dots.pop() {
                    value = self.b.member(span, value, name);
                }
                value
            }
        }
    }

    // ---- Expressions ----

    /// The expression inside `x as T`, `x satisfies T`, `<T>x`, `x!` and `f<T>`, and its places
    /// in the text. A chain of them is a loop: it does not count for the depth.
    #[inline(never)]
    fn unwrap(&mut self, it: &mut Expression<'a>) {
        let start = it.span().start;
        loop {
            let outer = it.span();
            let inner = match it {
                Expression::TSAsExpression(t) => t.expression.take_in(&self.b.arena),
                Expression::TSSatisfiesExpression(t) => t.expression.take_in(&self.b.arena),
                Expression::TSTypeAssertion(t) => t.expression.take_in(&self.b.arena),
                Expression::TSNonNullExpression(t) => t.expression.take_in(&self.b.arena),
                Expression::TSInstantiationExpression(t) => t.expression.take_in(&self.b.arena),
                _ => break,
            };
            self.cut_around(
                outer,
                inner.span(),
                matches!(
                    it,
                    Expression::TSNonNullExpression(_) | Expression::TSInstantiationExpression(_)
                ),
            );
            *it = inner;
        }
        // One step for the whole chain: every node around it that starts there asks for it.
        let to = it.span().start;
        if start < to {
            self.moved.insert(start, to);
        }
    }

    /// Everything of `outer` that is not `inner`. A type at the end, before a line that starts with
    /// `(`, `[` or a template: the lines would grow together, so a `;` stands there. (After `x!`
    /// and `f<T>` they do in TypeScript too.)
    fn cut_around(&mut self, outer: Span, inner: Span, mark: bool) {
        if outer.start < inner.start {
            self.cuts.cut(outer.start, inner.start);
        }
        self.cuts.cut(inner.end, outer.end);
        if inner.end < outer.end && !mark {
            let next = next_token(self.source, outer.end) as usize;
            if let Some(b'(' | b'[' | b'`') = self.source.as_bytes().get(next) {
                self.cuts.mark(next_token(self.source, inner.end), b';');
            }
        }
    }

    /// The target inside `x as T`, `x!` and the others on the left side of an assignment.
    #[inline(never)]
    fn unwrap_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        let outer = it.span();
        let (mut inner, mark) = match it {
            SimpleAssignmentTarget::TSAsExpression(t) => {
                (t.expression.take_in(&self.b.arena), false)
            }
            SimpleAssignmentTarget::TSSatisfiesExpression(t) => {
                (t.expression.take_in(&self.b.arena), false)
            }
            SimpleAssignmentTarget::TSTypeAssertion(t) => {
                (t.expression.take_in(&self.b.arena), false)
            }
            SimpleAssignmentTarget::TSNonNullExpression(t) => {
                (t.expression.take_in(&self.b.arena), true)
            }
            _ => return,
        };
        self.cut_around(outer, inner.span(), mark);
        if outer.start < inner.span().start {
            self.moved.insert(outer.start, inner.span().start);
        }
        loop {
            self.unwrap(&mut inner);
            let next = match inner {
                Expression::ParenthesizedExpression(ref mut p) => {
                    p.expression.take_in(&self.b.arena)
                }
                Expression::Identifier(id) => {
                    *it = SimpleAssignmentTarget::AssignmentTargetIdentifier(id);
                    return;
                }
                Expression::StaticMemberExpression(m) => {
                    *it = SimpleAssignmentTarget::StaticMemberExpression(m);
                    return;
                }
                Expression::ComputedMemberExpression(m) => {
                    *it = SimpleAssignmentTarget::ComputedMemberExpression(m);
                    return;
                }
                Expression::PrivateFieldExpression(m) => {
                    *it = SimpleAssignmentTarget::PrivateFieldExpression(m);
                    return;
                }
                _ => {
                    self.fail(outer, "Invalid left-hand side in assignment");
                    return;
                }
            };
            inner = next;
        }
    }

    /// `x!` as the last part of an optional chain.
    #[inline(never)]
    fn unwrap_chain(&mut self, it: &mut ChainElement<'a>) {
        while let ChainElement::TSNonNullExpression(t) = it {
            let outer = t.span;
            let mut inner = t.expression.take_in(&self.b.arena);
            self.cut_around(outer, inner.span(), true);
            self.unwrap(&mut inner);
            *it = match inner {
                Expression::CallExpression(c) => ChainElement::CallExpression(c),
                Expression::StaticMemberExpression(m) => ChainElement::StaticMemberExpression(m),
                Expression::ComputedMemberExpression(m) => {
                    ChainElement::ComputedMemberExpression(m)
                }
                Expression::PrivateFieldExpression(m) => ChainElement::PrivateFieldExpression(m),
                Expression::ChainExpression(mut c) => c.expression.take_in(&self.b.arena),
                _ => {
                    self.fail(outer, "Invalid optional chain");
                    return;
                }
            };
        }
    }

    // ---- Functions ----

    #[inline(never)]
    fn erase_signature(&mut self, it: &mut Function<'a>) {
        if let Some(list) = &it.type_parameters
            && list.span.start == it.span.start
        {
            // The function of a method starts at its parameters.
            it.span.start = it.params.span.start;
        }
        self.type_parameters(&mut it.type_parameters);
        if let Some(this) = it.this_param.take() {
            self.cuts.cut(this.span.start, this.span.end);
            self.cut_byte(this.span.end, b',');
        }
        if let Some(t) = it.return_type.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
    }

    #[inline(never)]
    fn erase_arrow_signature(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        let params = it.params.span;
        // No line terminator can stand between `async` and `(`, nor between `)` and `=>`. The
        // parenthesis moves over the lines of the type.
        if let Some(t) = it.type_parameters.take() {
            self.cuts.cut(t.span.start, t.span.end);
            if !it.r#async {
                self.moved.insert(t.span.start, params.start);
            } else if has_line(self.source, t.span.start, params.start) {
                self.cuts.cut(params.start, params.start + 1);
                self.cuts.mark(t.span.start, b'(');
            }
        }
        if let Some(t) = it.return_type.take() {
            self.cuts.cut(t.span.start, t.span.end);
            if has_line(self.source, params.end, t.span.end) {
                self.cuts.cut(params.end - 1, params.end);
                self.cuts.mark(t.span.end - 1, b')');
            }
        }
    }

    /// `?`, `: T` of a parameter.
    #[inline(never)]
    fn erase_parameter(&mut self, it: &mut FormalParameter<'a>) {
        if it.has_modifier() {
            // The class took the modifiers of the parameter properties (class.rs).
            self.fail(it.span, PROPERTY_OUTSIDE);
        }
        if std::mem::replace(&mut it.optional, false) {
            self.cut_byte(it.pattern.span().end, b'?');
        }
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
    }

    // ---- Enums ----

    /// The tables of the enums of `list` (enums.rs). True: this step lowers one of them.
    #[inline(never)]
    fn read_enums(&mut self, list: &ArenaVec<'a, Statement<'a>>) -> bool {
        let top = self.depth == self.top;
        let later = self.enums.enter(list, self.in_namespace, top, self.b);
        self.names |= later;
        true
    }

    #[inline(never)]
    fn lower_enums(&mut self, list: &mut ArenaVec<'a, Statement<'a>>) {
        for statement in list.iter_mut() {
            if enum_of(statement).is_some() {
                self.enums.lower(statement, self.b);
            }
        }
        self.enums.leave();
    }
}

/// `statement`, if it is a string and nothing else: a directive where it stands first.
fn bare_text<'s, 'a>(
    statement: &'s Statement<'a>,
) -> Option<(&'s ExpressionStatement<'a>, &'s StringLiteral<'a>)> {
    match statement {
        Statement::ExpressionStatement(it) => match &it.expression {
            Expression::StringLiteral(text) => Some((it, text)),
            _ => None,
        },
        _ => None,
    }
}

/// The enum that `statement` declares.
pub(super) fn enum_of<'s, 'a>(statement: &'s Statement<'a>) -> Option<&'s TSEnumDeclaration<'a>> {
    match statement {
        Statement::TSEnumDeclaration(it) => Some(it),
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::TSEnumDeclaration(it) => Some(it),
            _ => None,
        },
        _ => None,
    }
}

fn export_kind(name: &ExportSpecifier<'_>) -> (Span, ImportOrExportKind) {
    (name.span, name.export_kind)
}

/// Does the body of a namespace have a statement with a meaning? (The rule of node: a `declare`
/// form counts, a type, an empty statement, an overload and an empty namespace do not.) A dotted
/// name is a loop.
pub(super) fn has_value(mut body: &TSNamespaceDeclarationBody<'_>) -> bool {
    loop {
        match body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(it) => body = &it.body,
            TSNamespaceDeclarationBody::TSModuleBlock(it) => return block_value(it),
        }
    }
}

/// [`has_value`] of a block. Its depth is that of the braces in the text, which layer 0 bounds; the
/// check of the stack is for a small thread.
fn block_value(block: &TSModuleBlock<'_>) -> bool {
    let declaration = |it: &Declaration<'_>| match it {
        Declaration::FunctionDeclaration(it) => it.body.is_some(),
        Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => false,
        Declaration::TSNamespaceDeclaration(it) => has_value(&it.body),
        Declaration::TSGlobalDeclaration(it) => block_value(&it.body),
        Declaration::TSExternalModuleDeclaration(it) => {
            it.body.as_ref().is_some_and(|body| block_value(body))
        }
        Declaration::TSImportEqualsDeclaration(it) => it.import_kind != ImportOrExportKind::Type,
        _ => true,
    };
    l1::below_limit()
        || block.body.iter().any(|statement| match statement {
            Statement::EmptyStatement(_) => false,
            Statement::ExportDeclaration(it) => declaration(&it.declaration),
            Statement::ExportNamedDeclaration(it) => it.export_kind == ImportOrExportKind::Value,
            Statement::ExportFromDeclaration(it) => it.export_kind == ImportOrExportKind::Value,
            Statement::ExportAllDeclaration(it) => it.export_kind == ImportOrExportKind::Value,
            Statement::ImportDeclaration(it) => it.import_kind == ImportOrExportKind::Value,
            _ => statement.as_declaration().is_none_or(&declaration),
        })
}

/// Would the expression statement `text` be a block or a declaration, now that a type in front of it
/// is gone? (`async` and `let` can be more: the operator does no harm.)
fn starts_declaration(text: &str) -> bool {
    let words = ["function", "class", "async", "let"];
    text.starts_with('{') || words.iter().any(|word| starts_with_word(text, word))
}

/// Does this step have work at `statement`?
fn is_special(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::VariableDeclaration(it) => it.declare,
        Statement::FunctionDeclaration(it) => it.declare || it.body.is_none(),
        Statement::ClassDeclaration(it) => it.declare,
        Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::TSEnumDeclaration(_)
        | Statement::TSExternalModuleDeclaration(_)
        | Statement::TSNamespaceDeclaration(_)
        | Statement::TSGlobalDeclaration(_)
        | Statement::TSImportEqualsDeclaration(_)
        | Statement::ImportDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::ExportDefaultDeclaration(_)
        | Statement::ExportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::TSExportAssignment(_)
        | Statement::TSNamespaceExportDeclaration(_) => true,
        _ => false,
    }
}

impl<'a> VisitJsMut<'a> for Eraser<'a> {
    // ---- Layer 2 ----

    #[inline]
    fn enter_node(&mut self, _: AstType) {
        self.depth += 1;
        if self.depth > self.max {
            self.max = self.depth;
            if self.depth > self.cap {
                self.too_deep(false);
            }
        }
        if self.guarded && self.cap > 0 && l1::backstop(self.depth) {
            self.too_deep(true);
        }
    }

    #[inline]
    fn leave_node(&mut self, _: AstType) {
        self.depth -= 1;
    }

    #[inline]
    fn visit_span(&mut self, it: &mut Span) {
        self.at = it.start;
    }

    // The gated points of `depth.rs` that this walk has.

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        let mut outer = None;
        if is_wrapper(it) {
            outer = Some(it.span().end);
            self.unwrap(it);
        }
        if self.depth > self.cap {
            return;
        }
        walk_js_mut::walk_expression(self, it);
        if self.end.0 != 0 {
            let span = it.span_mut();
            if span.end == self.end.0 {
                span.end = self.end.1;
            }
        }
        if let Some(end) = outer {
            self.end = (end, it.span().end);
        }
        if !self.moved.is_empty() {
            self.move_start(it.span_mut());
        }
        if self.enums.active() {
            self.enums.read(it, self.b);
        }
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        if !std::mem::take(&mut self.in_list) && is_special(it) {
            // The body of an `if`, a loop or a label. The parser of TypeScript lets it through.
            let message = match it {
                Statement::ImportDeclaration(_) => IMPORT_OUTSIDE,
                _ if self.source[it.span().start as usize..].starts_with("export") => {
                    EXPORT_OUTSIDE
                }
                _ => "Declaration cannot appear in a single-statement context",
            };
            self.fail(it.span(), message);
        } else if self.depth <= self.cap {
            walk_js_mut::walk_statement(self, it);
            if !self.moved.is_empty() {
                let start = it.span().start;
                self.move_start(it.span_mut());
                let to = it.span().start;
                if start < to
                    && matches!(it, Statement::ExpressionStatement(_))
                    && starts_declaration(&self.source[to as usize..])
                {
                    self.hold(start, to, Hold::Comma);
                }
            }
        }
    }

    fn visit_binding_pattern(&mut self, it: &mut BindingPattern<'a>) {
        if self.depth <= self.cap {
            walk_js_mut::walk_binding_pattern(self, it);
        }
    }

    fn visit_assignment_target(&mut self, it: &mut AssignmentTarget<'a>) {
        if self.depth <= self.cap {
            walk_js_mut::walk_assignment_target(self, it);
        }
    }

    fn visit_ts_namespace_declaration_body(&mut self, it: &mut TSNamespaceDeclarationBody<'a>) {
        if self.depth <= self.cap {
            walk_js_mut::walk_ts_namespace_declaration_body(self, it);
        }
    }

    // ---- Statements ----

    fn visit_statements(&mut self, list: &mut ArenaVec<'a, Statement<'a>>) {
        let place = std::mem::replace(&mut self.place, Place::Inner);
        let enums = list.iter().any(is_special) && self.lower_list(list, place);
        self.directives_end = None;
        for statement in list.iter_mut() {
            self.in_list = true;
            self.visit_statement(statement);
        }
        if enums {
            self.lower_enums(list);
        }
    }

    fn visit_function_body(&mut self, it: &mut FunctionBody<'a>) {
        self.directives_end = it.directives.last().map(|it| it.span.end);
        walk_js_mut::walk_function_body(self, it);
        self.directives(&mut it.directives, &mut it.statements);
    }

    fn visit_program(&mut self, it: &mut Program<'a>) {
        self.directives_end = it.directives.last().map(|it| it.span.end);
        walk_js_mut::walk_program(self, it);
        self.directives(&mut it.directives, &mut it.body);
    }

    fn visit_ts_module_block(&mut self, it: &mut TSModuleBlock<'a>) {
        self.place = Place::Namespace;
        self.directives_end = it.directives.last().map(|it| it.span.end);
        let outer = std::mem::replace(&mut self.no_yield, true);
        let in_namespace = std::mem::replace(&mut self.in_namespace, true);
        walk_js_mut::walk_ts_module_block(self, it);
        self.directives(&mut it.directives, &mut it.body);
        self.no_yield = outer;
        self.in_namespace = in_namespace;
    }

    /// The body of a namespace becomes a function of its own, so nothing after this step would see
    /// a `return` at the top level. (In a function it ends the namespace, as in node.)
    fn visit_return_statement(&mut self, it: &mut ReturnStatement<'a>) {
        if self.in_namespace && !self.in_function {
            self.fail(it.span, "Illegal return statement");
        }
        let start = it.argument.as_ref().map(|it| it.span().start);
        walk_js_mut::walk_return_statement(self, it);
        if let (Some(start), Some(argument)) = (start, &it.argument) {
            self.hold_line(start, argument.span().start, Hold::Comma);
        }
    }

    fn visit_throw_statement(&mut self, it: &mut ThrowStatement<'a>) {
        let start = it.argument.span().start;
        walk_js_mut::walk_throw_statement(self, it);
        self.hold_line(start, it.argument.span().start, Hold::Comma);
    }

    fn visit_ts_enum_member(&mut self, it: &mut TSEnumMember<'a>) {
        let no_yield = std::mem::replace(&mut self.no_yield, true);
        walk_js_mut::walk_ts_enum_member(self, it);
        self.no_yield = no_yield;
    }

    fn visit_ts_enum_declaration(&mut self, it: &mut TSEnumDeclaration<'a>) {
        let outer = self.enums.open(it.id.span.start);
        walk_js_mut::walk_ts_enum_declaration(self, it);
        self.enums.close(outer);
    }

    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        if std::mem::replace(&mut it.definite, false) {
            self.cut_byte(it.id.span().end, b'!');
        }
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
        walk_js_mut::walk_variable_declarator(self, it);
    }

    fn visit_catch_parameter(&mut self, it: &mut CatchParameter<'a>) {
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
        walk_js_mut::walk_catch_parameter(self, it);
    }

    // ---- Functions and classes ----

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        if it.return_type.is_some() || it.type_parameters.is_some() || it.this_param.is_some() {
            self.erase_signature(it);
        }
        let outer = self.enums.enter_function();
        let no_yield = std::mem::replace(&mut self.no_yield, false);
        let in_function = !std::mem::take(&mut self.wrapper);
        let in_function = std::mem::replace(&mut self.in_function, in_function);
        walk_js_mut::walk_function(self, it, flags);
        self.no_yield = no_yield;
        self.in_function = in_function;
        self.enums.close(outer);
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        if it.return_type.is_some() || it.type_parameters.is_some() {
            self.erase_arrow_signature(it);
        }
        let outer = self.enums.enter_function();
        let in_function = std::mem::replace(&mut self.in_function, true);
        let start = it.body.span().start;
        walk_js_mut::walk_arrow_function_expression(self, it);
        let to = it.body.span().start;
        if start < to && self.source.as_bytes().get(to as usize) == Some(&b'{') {
            // `() => <T>{ a: 1 }`.
            self.hold(start, to, Hold::Operand);
        }
        self.in_function = in_function;
        self.enums.close(outer);
    }

    fn visit_formal_parameter(&mut self, it: &mut FormalParameter<'a>) {
        if it.type_annotation.is_some() || it.optional || it.has_modifier() {
            self.erase_parameter(it);
        }
        walk_js_mut::walk_formal_parameter(self, it);
    }

    fn visit_formal_parameter_rest(&mut self, it: &mut FormalParameterRest<'a>) {
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
        walk_js_mut::walk_formal_parameter_rest(self, it);
    }

    fn visit_class(&mut self, it: &mut Class<'a>) {
        let outer = self.enums.enter_function();
        self.lower_class(it);
        self.enums.close(outer);
    }

    fn visit_method_definition(&mut self, it: &mut MethodDefinition<'a>) {
        if it.kind.is_constructor() {
            self.lower_constructor(it);
        } else {
            walk_js_mut::walk_method_definition(self, it);
        }
    }

    fn visit_property_definition(&mut self, it: &mut PropertyDefinition<'a>) {
        self.erase_field_type(it);
        walk_js_mut::walk_property_definition(self, it);
    }

    fn visit_accessor_property(&mut self, it: &mut AccessorProperty<'a>) {
        if std::mem::replace(&mut it.definite, false) {
            self.cut_key_mark(it.key.span().end, it.key.is_computed(), b'!');
        }
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
        }
        walk_js_mut::walk_accessor_property(self, it);
    }

    fn visit_decorator(&mut self, it: &mut Decorator<'a>) {
        self.refuse_decorator(it.span);
    }

    // ---- Expressions ----

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if matches!(
            it,
            SimpleAssignmentTarget::TSAsExpression(_)
                | SimpleAssignmentTarget::TSSatisfiesExpression(_)
                | SimpleAssignmentTarget::TSNonNullExpression(_)
                | SimpleAssignmentTarget::TSTypeAssertion(_)
        ) {
            self.unwrap_target(it);
        }
        walk_js_mut::walk_simple_assignment_target(self, it);
    }

    fn visit_chain_element(&mut self, it: &mut ChainElement<'a>) {
        let mut outer = None;
        if matches!(it, ChainElement::TSNonNullExpression(_)) {
            outer = Some(it.span().end);
            self.unwrap_chain(it);
        }
        walk_js_mut::walk_chain_element(self, it);
        if let Some(end) = outer {
            self.end = (end, it.span().end);
        }
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        self.type_arguments(&mut it.type_arguments);
        walk_js_mut::walk_call_expression(self, it);
        if matches!(it.callee, Expression::Super(_)) {
            self.supers += 1;
        }
        Enums::undo_read(&mut it.callee, self.b);
    }

    fn visit_new_expression(&mut self, it: &mut NewExpression<'a>) {
        let list = it.type_arguments.as_ref().map(|list| list.span.end);
        self.type_arguments(&mut it.type_arguments);
        walk_js_mut::walk_new_expression(self, it);
        if list == Some(it.span.end) {
            // `new A<T>` with no parentheses.
            self.end = (it.span.end, it.callee.span().end);
            it.span.end = self.end.1;
        }
        Enums::undo_read(&mut it.callee, self.b);
    }

    fn visit_tagged_template_expression(&mut self, it: &mut TaggedTemplateExpression<'a>) {
        self.type_arguments(&mut it.type_arguments);
        walk_js_mut::walk_tagged_template_expression(self, it);
        Enums::undo_read(&mut it.tag, self.b);
    }

    /// The body becomes a function of its own. (`await`, `break` and `super` are errors of the
    /// passes that JavaScript has too: they see that function.)
    fn visit_yield_expression(&mut self, it: &mut YieldExpression<'a>) {
        if self.no_yield {
            self.fail(
                it.span,
                "A 'yield' expression is only allowed in a generator body",
            );
        }
        let start = it.argument.as_ref().map(|it| it.span().start);
        walk_js_mut::walk_yield_expression(self, it);
        if let (Some(start), Some(argument), false) = (start, &it.argument, it.delegate) {
            // `yield a, b` is `(yield a), b`.
            let hold = match argument {
                Expression::ArrowFunctionExpression(_) => Hold::Arrow,
                _ => Hold::Operand,
            };
            self.hold_line(start, argument.span().start, hold);
        }
    }

    fn visit_unary_expression(&mut self, it: &mut UnaryExpression<'a>) {
        walk_js_mut::walk_unary_expression(self, it);
        if it.operator == UnaryOperator::Delete {
            Enums::undo_read(&mut it.argument, self.b);
        }
    }
}

#[inline]
fn is_wrapper(it: &Expression<'_>) -> bool {
    matches!(
        it,
        Expression::TSAsExpression(_)
            | Expression::TSSatisfiesExpression(_)
            | Expression::TSTypeAssertion(_)
            | Expression::TSNonNullExpression(_)
            | Expression::TSInstantiationExpression(_)
    )
}
