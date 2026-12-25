//! Classes: what TypeScript writes in a class, parameter properties, and fields with `[[Set]]`.
//!
//! ```text
//! class A extends B { constructor(public x: number, y) { super(y); f() } }
//!   class A extends B { x; constructor(x, y) { super(y); this.x = x; f() } }
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | C1 | A parameter property makes a field in front of the others, and an assignment at the start of the constructor or after `super()` | node; the field has `[[Define]]` |
//! | C2 | A `super()` that is no statement of its own, or one of many, is `(super(), .init(), this)`. The constant `.init` at the start of the body is an arrow function with the assignments | the names of the parameters stay visible in it, and no text can say `.init`. The function itself has no name, so no stack shows one. With a `super()` in the parameters the assignments stand at the start of the body, as in the output of tsc |
//! | C3 | `useDefineForClassFields: false`: a public field with no value goes, and one with a value is a store with `[[Set]]`. If a class has such a store, its private fields are there before the first one, and their values are stores too. If it has none, its private fields are those of JavaScript | TypeScript |
//! | C4 | The stores come after the parameter properties. They are statements of the constructor if their code means the same there ([`Values`]): that is the output of tsc, and it needs no call | TypeScript puts all of them in the constructor |
//! | C5 | Else they stay fields with the mark `!`. If the constructor has parameter properties, or parameters with code in them, the class has the mark `abstract`, and the constructor has two markers: `(void this)<>` defines the private names, `this<>` runs the fields (`class_fields.rs`, late fields) | the scope of the values is that of the class |
//! | C6 | A class with no `extends` and no constructor gets an empty constructor for such stores | the same: tsc writes one. With `extends` the initializer is cheaper than the constructor of tsc, which spreads `arguments` |

use std::collections::HashSet;

use oxc_allocator::{ArenaVec, TakeIn};
use oxc_ast::ast::{
    AccessorPropertyType, ArrowFunctionBody, AssignmentTarget, BindingIdentifier, BindingPattern,
    CallExpression, Class, ClassElement, ComputedMemberExpression, Expression, FormalParameterKind,
    FormalParameters, Function, FunctionBody, FunctionType, IdentifierReference, MethodDefinition,
    MethodDefinitionKind, MethodDefinitionType, NewTarget, PrivateFieldExpression,
    PrivateIdentifier, PropertyDefinition, PropertyDefinitionType, PropertyKey, Statement,
    TSTypeParameterInstantiation, UnaryOperator, VariableDeclarationKind,
};
use oxc_ast_visit::{VisitJsMut, walk_js_mut};
use oxc_semantic::ScopeFlags;
use oxc_span::{GetSpan, Span};

use super::build::{Build, after, before};
use super::erase::Eraser;
use super::text::{next_token, starts_with_word};

/// The constant of C2.
const INIT: &str = ".init";

/// What the walk of a constructor has to know of its class, and what the class learns from it.
#[derive(Clone, Copy, Default)]
pub(super) struct ClassPlan {
    /// The class has `extends`.
    derived: bool,
    /// C3: a public instance field has a value.
    stores: bool,
    due: Due,
}

/// When the stores of C3 run.
#[derive(Clone, Copy, Default)]
enum Due {
    /// When JavaScript runs the fields: at the start of the constructor, or after each `super()`.
    #[default]
    First,
    /// In the constructor: the parameter properties are the statements from `first` on, and the stores
    /// come in front of `statement`. `late`: [`Due::First`] would be another program.
    At {
        first: usize,
        statement: usize,
        late: bool,
    },
    /// At the markers in `.init` (C2).
    Marked,
}

/// A parameter property.
#[derive(Clone, Copy)]
struct Property<'a> {
    name: &'a str,
    span: Span,
}

impl<'a> Eraser<'a> {
    pub(super) fn lower_class(&mut self, it: &mut Class<'a>) {
        let first = it.decorators.first().map(|it| it.span);
        if let Some(span) = first.or_else(|| it.body.body.iter().find_map(decorator_of)) {
            // Before the text is read: the name of a decorator can be any text.
            self.refuse_decorator(span);
            return;
        }
        if it.r#abstract
            || it.type_parameters.is_some()
            || !it.implements.is_empty()
            || it
                .heritage
                .as_ref()
                .is_some_and(|h| h.type_arguments.is_some())
        {
            self.erase_class_head(it);
        }
        self.lower_elements(it);
        let plan = ClassPlan {
            derived: it.heritage.is_some(),
            stores: !self.define
                && it.body.body.iter().any(|element| {
                    store(element)
                        .is_some_and(|p| !matches!(p.key, PropertyKey::PrivateIdentifier(_)))
                }),
            due: Due::First,
        };
        let outer = std::mem::replace(&mut self.class, plan);
        walk_js_mut::walk_class(self, it);
        let plan = std::mem::replace(&mut self.class, outer);
        if !self.define {
            self.set_fields(it, plan);
        }
    }

    /// `abstract`, type parameters, type arguments and `implements`.
    #[inline(never)]
    fn erase_class_head(&mut self, it: &mut Class<'a>) {
        let mut end = it.id.as_ref().map_or(it.span.start, |id| id.span.end);
        if std::mem::replace(&mut it.r#abstract, false) {
            let class = self.cut_modifiers(it.span.start, self.class_keyword(it.span));
            it.span.start = class;
        }
        if let Some(list) = it.type_parameters.take() {
            self.cuts.cut(list.span.start, list.span.end);
            end = list.span.end;
        }
        if let Some(heritage) = &mut it.heritage {
            end = heritage.expression.span().end;
            if let Some(list) = &heritage.type_arguments {
                end = list.span.end;
            }
            self.type_arguments(&mut heritage.type_arguments);
        }
        if let Some(last) = it.implements.last() {
            // From the keyword on. A class without a name has `class` in front of it.
            let mut from = next_token(self.source, end);
            if self.source[from as usize..].starts_with("abstract") {
                from = next_token(self.source, from + 8);
            }
            if it.id.is_none() && self.source[from as usize..].starts_with("class") {
                from = next_token(self.source, from + 5);
            }
            self.cuts.cut(from, last.span.end);
            it.implements.clear();
        }
    }

    /// The place of `class` in a class that starts with `abstract`.
    fn class_keyword(&self, class: Span) -> u32 {
        next_token(self.source, class.start + "abstract".len() as u32)
    }

    /// The elements that have no meaning go, and the fields of the parameter properties come (C1).
    fn lower_elements(&mut self, it: &mut Class<'a>) {
        let mut last: Option<Span> = None;
        let mut constructor = None;
        let mut open_field = false;
        let mut index = 0;
        it.body.body.retain_mut(|element| {
            let span = element.span();
            let keep = keeps(element);
            if keep {
                self.erase_element(element);
                let start = element.span().start;
                if open_field
                    && start > span.start
                    && continues_line(&self.source[start as usize..])
                {
                    self.cuts.mark(span.start, b';');
                }
                open_field = matches!(element, ClassElement::PropertyDefinition(_))
                    && self.source.as_bytes().get(span.end as usize - 1) != Some(&b';');
                if let ClassElement::MethodDefinition(m) = element
                    && m.kind.is_constructor()
                {
                    constructor = Some(index);
                }
                last = Some(span);
                index += 1;
            } else {
                self.cuts.cut(span.start, span.end);
                // A field without `;` and what stands after the erased element would be one.
                if open_field && last.is_some() {
                    self.cuts.mark(span.start, b';');
                }
            }
            keep
        });
        let constructor = constructor.and_then(|i| it.body.body.get(i));
        let Some(ClassElement::MethodDefinition(m)) = constructor else {
            return;
        };
        let mut fields = Vec::new();
        for param in &m.value.params.items {
            if param.has_modifier() {
                match &param.pattern {
                    BindingPattern::BindingIdentifier(id) if self.define => {
                        fields.push(self.field(Property {
                            name: id.name.as_str(),
                            span: id.span,
                        }));
                    }
                    BindingPattern::BindingIdentifier(_) => {}
                    pattern => self.fail(
                        pattern.span(),
                        "A parameter property must be an identifier or an assignment pattern",
                    ),
                }
            }
        }
        it.body.body.splice(0..0, fields);
    }

    /// The field `x;` of a parameter property.
    fn field(&self, property: Property<'a>) -> ClassElement<'a> {
        let ast = self.b.ast();
        let field = PropertyDefinition::boxed(
            property.span,
            PropertyDefinitionType::PropertyDefinition,
            ArenaVec::new_in(&ast),
            PropertyKey::new_static_identifier(property.span, property.name, &ast),
            None,
            None,
            false,
            false,
            false,
            false,
            false,
            false,
            None,
            &ast,
        );
        ClassElement::PropertyDefinition(field)
    }

    /// The words and marks of an element that stays.
    fn erase_element(&mut self, element: &mut ClassElement<'a>) {
        match element {
            ClassElement::MethodDefinition(m) => {
                if m.accessibility.is_some() || m.r#override {
                    m.span.start = self.cut_modifiers(m.span.start, m.key.span().start);
                }
                if std::mem::replace(&mut m.optional, false) {
                    self.cut_key_mark(m.key.span().end, m.key.is_computed(), b'?');
                }
            }
            ClassElement::PropertyDefinition(p) => {
                if p.accessibility.is_some() || p.r#override || p.readonly {
                    p.span.start = self.cut_modifiers(p.span.start, p.key.span().start);
                }
            }
            ClassElement::AccessorProperty(p) if p.accessibility.is_some() || p.r#override => {
                p.span.start = self.cut_modifiers(p.span.start, p.key.span().start);
            }
            _ => {}
        }
    }

    /// `?`, `!` and `: T` of a field.
    pub(super) fn erase_field_type(&mut self, it: &mut PropertyDefinition<'a>) {
        let end = it.key.span().end;
        if std::mem::replace(&mut it.optional, false) {
            self.cut_key_mark(end, it.key.is_computed(), b'?');
        }
        if std::mem::replace(&mut it.definite, false) {
            self.cut_key_mark(end, it.key.is_computed(), b'!');
        }
        if let Some(t) = it.type_annotation.take() {
            self.cuts.cut(t.span.start, t.span.end);
            // `get: T` and then a line `x() {}` would be a getter.
            if it.value.is_none()
                && self.source.as_bytes().get(it.span.end as usize - 1) != Some(&b';')
                && matches!(&it.key, PropertyKey::StaticIdentifier(key)
                    if matches!(key.name.as_str(), "get" | "set" | "static"))
            {
                self.cuts.mark(t.span.start, b';');
            }
        }
    }

    // ---- The constructor ----

    pub(super) fn lower_constructor(&mut self, it: &mut MethodDefinition<'a>) {
        let mut properties = Vec::new();
        let mut simple = it.value.params.rest.is_none();
        for param in &mut it.value.params.items {
            simple &= param.initializer.is_none()
                && matches!(param.pattern, BindingPattern::BindingIdentifier(_));
            if param.has_modifier() {
                param.accessibility = None;
                param.readonly = false;
                param.r#override = false;
                if let BindingPattern::BindingIdentifier(id) = &param.pattern {
                    properties.push(Property {
                        name: id.name.as_str(),
                        span: id.span,
                    });
                }
            }
        }
        let supers = self.supers;
        walk_js_mut::walk_method_definition(self, it);
        let supers = self.supers - supers;
        let ClassPlan {
            derived, stores, ..
        } = self.class;
        let function = &mut *it.value;
        let Some(body) = &mut function.body else {
            return;
        };
        if properties.is_empty() && !stores {
            return;
        }
        let sets = Sets {
            b: self.b,
            properties,
        };
        let count = sets.properties.len();
        // With no `super()` in sight the assignments find no `this`: tsc and node do the same.
        if !derived || supers == 0 {
            body.statements.splice(0..0, sets.statements());
            if !derived {
                self.class.due = Due::At {
                    first: 0,
                    statement: count,
                    late: count > 0 || !simple,
                };
            }
            return;
        }
        let own = body.statements.iter().position(is_super_statement);
        if let (Some(at), 1) = (own, supers) {
            body.statements.splice(at + 1..at + 1, sets.statements());
            self.class.due = Due::At {
                first: at + 1,
                statement: at + 1 + count,
                late: count > 0,
            };
            return;
        }
        if count == 0 {
            return;
        }
        // C2.
        let at = before(body.span);
        let mut sites = SuperSites {
            b: self.b,
            found: 0,
            init: false,
        };
        sites.visit_formal_parameters(&mut function.params);
        let in_params = sites.found > 0;
        if !in_params {
            sites.init = true;
            walk_js_mut::walk_function_body(&mut sites, body);
        }
        if in_params || sites.found == 0 {
            // It ran in front of the body, or only a class in the body has one.
            body.statements.splice(0..0, sets.statements());
            self.class.due = Due::At {
                first: 0,
                statement: count,
                late: true,
            };
            return;
        }
        if stores {
            self.class.due = Due::Marked;
        }
        let init = sets.arrow(at, stores);
        let id = BindingIdentifier::new(at, INIT, &self.b.ast());
        let init = self
            .b
            .declaration(at, VariableDeclarationKind::Const, id, Some(init));
        body.statements
            .insert(0, Statement::VariableDeclaration(init));
    }

    // ---- C3, C4 and C5 ----

    /// The fields of a class with `[[Set]]`.
    #[inline(never)]
    fn set_fields(&mut self, it: &mut Class<'a>, mut plan: ClassPlan) {
        // The parameter properties have no fields here, so this is every field of the text.
        it.body.body.retain_mut(|element| {
            let ClassElement::PropertyDefinition(p) = element else {
                return true;
            };
            if matches!(p.key, PropertyKey::PrivateIdentifier(_)) {
                return true;
            }
            p.definite = true;
            p.value.is_some() || key_runs(&p.key)
        });
        let constructors = it.body.body.iter().filter(|it| is_constructor(it));
        if !plan.stores || self.stop.is_some() || constructors.count() > 1 {
            // `plan` is that of the last constructor. Two are an early error of oxc_semantic.
            return;
        }
        let mut values = Values::default();
        let mut fixed = true;
        for element in &mut it.body.body {
            fixed &= store(element).is_none_or(|p| is_fixed(&p.key));
            if store(element).is_some()
                && let ClassElement::PropertyDefinition(p) = element
                && let Some(value) = &mut p.value
            {
                values.visit_expression(value);
            }
        }
        let at = before(it.body.span);
        if fixed && !values.fixed && !plan.derived && !it.body.body.iter().any(is_constructor) {
            // C6.
            let constructor = empty_constructor(self.b, it.body.span);
            it.body.body.insert(0, constructor);
            plan.due = Due::At {
                first: 0,
                statement: 0,
                late: false,
            };
        }
        let late = matches!(plan.due, Due::Marked | Due::At { late: true, .. });
        let constructor = it.body.body.iter_mut().find_map(|element| match element {
            ClassElement::MethodDefinition(m) if m.kind.is_constructor() => Some(&mut m.value),
            _ => None,
        });
        if let (
            Due::At {
                first, statement, ..
            },
            Some(constructor),
        ) = (plan.due, constructor)
        {
            if fixed && values.can_move(constructor) {
                self.deeper |= values.class;
                self.move_stores(it, statement);
                return;
            }
            if late && let Some(body) = &mut constructor.body {
                let b = self.b;
                body.statements.insert(statement, run_fields(b, at));
                // A base class has them before its parameters (`class_fields.rs`).
                if plan.derived {
                    body.statements.insert(first, private_names(b, at));
                }
            }
        }
        it.r#abstract = late;
        for element in &mut it.body.body {
            if let ClassElement::PropertyDefinition(p) = element
                && !p.r#static
            {
                p.definite = true;
            }
        }
    }

    /// C4: the stores are statements in front of the statement `at` of the constructor.
    fn move_stores(&self, it: &mut Class<'a>, at: usize) {
        let b = self.b;
        let mut stores = Vec::new();
        it.body.body.retain_mut(|element| {
            if store(element).is_none() {
                return true;
            }
            let ClassElement::PropertyDefinition(p) = element else {
                return true;
            };
            let Some(value) = p.value.take() else {
                return true;
            };
            // A private field stays, with no value.
            let private = match &p.key {
                PropertyKey::PrivateIdentifier(id) => Some((id.span, id.name)),
                _ => None,
            };
            let target = match private {
                Some((span, name)) => {
                    let ast = b.ast();
                    let this = Expression::new_this_expression(span, &ast);
                    let id = PrivateIdentifier::new(span, name, &ast);
                    let member = PrivateFieldExpression::boxed(span, this, id, false, &ast);
                    AssignmentTarget::PrivateFieldExpression(member)
                }
                None => store_target(b, p.key.take_in(&b.arena)),
            };
            stores.push(b.statement(p.span, b.assign(p.span, target, value)));
            private.is_some()
        });
        for element in &mut it.body.body {
            if let ClassElement::MethodDefinition(m) = element
                && m.kind.is_constructor()
                && let Some(body) = &mut m.value.body
            {
                body.statements.splice(at..at, stores);
                return;
            }
        }
    }
}

fn is_constructor(element: &ClassElement<'_>) -> bool {
    matches!(element, ClassElement::MethodDefinition(m) if m.kind.is_constructor())
}

/// `constructor() {}`, at the body of its class.
fn empty_constructor<'a>(b: Build<'a>, at: Span) -> ClassElement<'a> {
    let ast = b.ast();
    let params = no_params(b, before(at), FormalParameterKind::UniqueFormalParameters);
    let (directives, statements) = (ArenaVec::new_in(&ast), ArenaVec::new_in(&ast));
    let body = FunctionBody::boxed(at, directives, statements, &ast);
    let function = Function::boxed(
        at,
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
    let method = MethodDefinition::boxed(
        before(at),
        MethodDefinitionType::MethodDefinition,
        ArenaVec::new_in(&ast),
        PropertyKey::new_static_identifier(before(at), "constructor", &ast),
        function,
        MethodDefinitionKind::Constructor,
        false,
        false,
        false,
        None,
        &ast,
    );
    ClassElement::MethodDefinition(method)
}

/// `this.key`, where the place of `this` is that of the key ([`is_fixed`]).
fn store_target<'a>(b: Build<'a>, key: PropertyKey<'a>) -> AssignmentTarget<'a> {
    let (span, ast) = (key.span(), b.ast());
    let this = Expression::new_this_expression(span, &ast);
    let key = match key {
        PropertyKey::StaticIdentifier(id) => {
            let member = b.member_box(span, this, id.name.as_str());
            return AssignmentTarget::StaticMemberExpression(member);
        }
        PropertyKey::StaticStringLiteral(it) => Expression::StringLiteral(it),
        PropertyKey::StaticNumericLiteral(it) => Expression::NumericLiteral(it),
        PropertyKey::StaticBigIntLiteral(it) => Expression::BigIntLiteral(it),
        key => key.into_expression(),
    };
    let member = ComputedMemberExpression::boxed(span, this, key, false, &ast);
    AssignmentTarget::ComputedMemberExpression(member)
}

/// The instance field `element`, if it has a value.
fn store<'e, 'a>(element: &'e ClassElement<'a>) -> Option<&'e PropertyDefinition<'a>> {
    match element {
        ClassElement::PropertyDefinition(p) if !p.r#static && p.value.is_some() => Some(p),
        _ => None,
    }
}

/// A key that is the same at each place: no code runs for it.
fn is_fixed(key: &PropertyKey<'_>) -> bool {
    !key.is_computed()
        || matches!(
            key,
            PropertyKey::StringLiteral(_)
                | PropertyKey::NumericLiteral(_)
                | PropertyKey::BigIntLiteral(_)
        )
}

/// tsc keeps the key of a field with no value, if it is more than a name or a literal
/// (`declare const id: unique symbol; class A { [id]: true }` reads no `id`).
fn key_runs(key: &PropertyKey<'_>) -> bool {
    !is_fixed(key)
        && !matches!(
            key,
            PropertyKey::Identifier(_)
                | PropertyKey::ThisExpression(_)
                | PropertyKey::BooleanLiteral(_)
                | PropertyKey::NullLiteral(_)
        )
        && !matches!(key, PropertyKey::TemplateLiteral(it) if it.expressions.is_empty())
}

/// `this<>`: BytecodeGen runs the late fields of the class here (C5).
fn run_fields(b: Build<'_>, at: Span) -> Statement<'_> {
    marker(b, at, Expression::new_this_expression(at, &b.ast()))
}

/// `(void this)<>`: the new object gets the private names of a class with late fields here (C5).
fn private_names(b: Build<'_>, at: Span) -> Statement<'_> {
    let ast = b.ast();
    let this = Expression::new_this_expression(at, &ast);
    let void = Expression::new_unary_expression(at, UnaryOperator::Void, this, &ast);
    marker(b, at, void)
}

fn marker<'a>(b: Build<'a>, at: Span, what: Expression<'a>) -> Statement<'a> {
    let ast = b.ast();
    let none = TSTypeParameterInstantiation::boxed(at, ArenaVec::new_in(&ast), &ast);
    let marker = Expression::new_ts_instantiation_expression(at, what, none, &ast);
    b.statement(at, marker)
}

/// What the values of the fields of one class use.
#[derive(Default)]
struct Values<'a> {
    /// Every name that is read, also in a function in a value.
    names: HashSet<&'a str>,
    /// `eval()`, `arguments`, `new.target` or `super()`: another meaning in a constructor.
    fixed: bool,
    /// A value has a class in it, whose own stores can have moved too.
    class: bool,
}

impl<'a> Values<'a> {
    /// The values mean the same in the body of `constructor`: it declares none of their names.
    fn can_move(&self, constructor: &mut Function<'a>) -> bool {
        if self.fixed || self.names.is_empty() {
            return !self.fixed;
        }
        let mut declared = Declared {
            names: &self.names,
            found: false,
        };
        walk_js_mut::walk_function(&mut declared, constructor, ScopeFlags::empty());
        !declared.found
    }
}

impl<'a> VisitJsMut<'a> for Values<'a> {
    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        let name = it.name.as_str();
        self.fixed |= name == "arguments";
        self.names.insert(name);
    }

    fn visit_new_target(&mut self, _: &mut NewTarget) {
        self.fixed = true;
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        let eval = matches!(it.callee.get_inner_expression(), Expression::Identifier(id)
            if id.name == "eval");
        self.fixed |= eval || is_super(it);
        walk_js_mut::walk_call_expression(self, it);
    }

    fn visit_class(&mut self, it: &mut Class<'a>) {
        self.class = true;
        walk_js_mut::walk_class(self, it);
    }
}

/// The walk of a constructor that looks for a declaration of one of `names`, also in an inner
/// function.
struct Declared<'v, 'a> {
    names: &'v HashSet<&'a str>,
    found: bool,
}

impl<'a> VisitJsMut<'a> for Declared<'_, 'a> {
    fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
        self.found |= self.names.contains(it.name.as_str());
    }
}

/// The place of the first decorator of `element`, in the order of the text.
fn decorator_of(element: &ClassElement<'_>) -> Option<Span> {
    let first = match element {
        ClassElement::MethodDefinition(m) => {
            let params = &m.value.params;
            let rest = params.rest.iter().flat_map(|it| &it.decorators);
            let params = params.items.iter().flat_map(|it| &it.decorators);
            m.decorators.iter().chain(params).chain(rest).next()
        }
        ClassElement::PropertyDefinition(p) => p.decorators.first(),
        ClassElement::AccessorProperty(p) => p.decorators.first(),
        ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => None,
    };
    first.map(|it| it.span)
}

/// Has the element a meaning at run time?
fn keeps(element: &ClassElement<'_>) -> bool {
    match element {
        ClassElement::StaticBlock(_) => true,
        ClassElement::MethodDefinition(m) => {
            m.r#type == MethodDefinitionType::MethodDefinition && m.value.body.is_some()
        }
        ClassElement::PropertyDefinition(p) => {
            !p.declare && p.r#type == PropertyDefinitionType::PropertyDefinition
        }
        ClassElement::AccessorProperty(p) => p.r#type == AccessorPropertyType::AccessorProperty,
        ClassElement::TSIndexSignature(_) => false,
    }
}

/// Would `text`, the rest of a class body without the modifiers of its first element, go on with the
/// initializer of the field in front of it?
fn continues_line(text: &str) -> bool {
    text.starts_with(['*', '['])
        || starts_with_word(text, "in")
        || starts_with_word(text, "instanceof")
}

fn is_super_statement(statement: &Statement<'_>) -> bool {
    matches!(statement, Statement::ExpressionStatement(it)
        if matches!(&it.expression, Expression::CallExpression(c) if is_super(c)))
}

fn is_super(call: &CallExpression<'_>) -> bool {
    matches!(call.callee, Expression::Super(_))
}

fn no_params<'a>(
    b: Build<'a>,
    at: Span,
    kind: FormalParameterKind,
) -> oxc_allocator::ArenaBox<'a, FormalParameters<'a>> {
    let ast = b.ast();
    FormalParameters::boxed(at, kind, ArenaVec::new_in(&ast), None, &ast)
}

/// The parameter properties of a constructor.
struct Sets<'a> {
    b: Build<'a>,
    properties: Vec<Property<'a>>,
}

impl<'a> Sets<'a> {
    /// `this.x = x`, at the parameter.
    fn statements(self) -> impl Iterator<Item = Statement<'a>> {
        let b = self.b;
        self.properties
            .into_iter()
            .map(move |Property { name, span }| {
                let this = Expression::new_this_expression(span, &b.ast());
                let member = b.member_box(span, this, name);
                let target = AssignmentTarget::StaticMemberExpression(member);
                b.statement(span, b.assign(span, target, b.ident(span, name)))
            })
    }

    /// `() => { sets }`, with the markers of the fields if they are due. One expression in a sequence
    /// gets no name from its place.
    fn arrow(self, at: Span, fields: bool) -> Expression<'a> {
        let b = self.b;
        let ast = b.ast();
        let mut body = ArenaVec::new_in(&ast);
        if fields {
            body.push(private_names(b, at));
        }
        body.extend(self.statements());
        if fields {
            body.push(run_fields(b, at));
        }
        let body = FunctionBody::boxed(at, ArenaVec::new_in(&ast), body, &ast);
        let params = no_params(b, at, FormalParameterKind::ArrowFormalParameters);
        let body = ArrowFunctionBody::FunctionBody(body);
        let arrow =
            Expression::new_arrow_function_expression(at, false, None, params, None, body, &ast);
        Expression::new_sequence_expression(at, b.vec([arrow]), &ast)
    }
}

/// C2: every `super()` of one constructor.
struct SuperSites<'a> {
    b: Build<'a>,
    found: u32,
    /// Put the call of `.init` after each.
    init: bool,
}

impl<'a> VisitJsMut<'a> for SuperSites<'a> {
    /// Its `super` is another one.
    fn visit_function(&mut self, _: &mut Function<'a>, _: ScopeFlags) {}

    /// Only what runs in the constructor: the heritage and the computed keys.
    fn visit_class(&mut self, it: &mut Class<'a>) {
        if let Some(heritage) = &mut it.heritage {
            self.visit_expression(&mut heritage.expression);
        }
        for element in &mut it.body.body {
            match element {
                ClassElement::MethodDefinition(m) => self.visit_property_key(&mut m.key),
                ClassElement::PropertyDefinition(p) => self.visit_property_key(&mut p.key),
                ClassElement::AccessorProperty(p) => self.visit_property_key(&mut p.key),
                _ => {}
            }
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        walk_js_mut::walk_expression(self, it);
        if matches!(it, Expression::CallExpression(c) if is_super(c)) {
            self.found += 1;
            if !self.init {
                return;
            }
            let span = it.span();
            let end = after(span);
            let ast = self.b.ast();
            let init = self.b.call(end, self.b.ident(end, INIT), None);
            let this = Expression::new_this_expression(end, &ast);
            let call = it.take_in(&self.b.arena);
            *it = Expression::new_sequence_expression(span, self.b.vec([call, init, this]), &ast);
        }
    }
}
