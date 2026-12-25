//! Step 2: namespaces, and the enums that need the scopes of the program. Only a program that has
//! one of them runs it: oxc_semantic over the program of step 1, one walk that reads the
//! declarations, and one that lowers them.
//!
//! ```text
//! namespace N { export let x = 1; export function f() { return x } x++ }
//!   var N;
//!   (function (N) { N.x = 1; function f() { return N.x } N.f = f; N.x++ })(N || (N = {}));
//! namespace A.B { .. }                    export namespace B inside A
//!   (function (A) { (function (B) { .. })(A.B || (A.B = {})) })(A || (A = {}));
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | N1 | An exported variable, enum, namespace or `import x =` lives only in the object: every use is `N.x`. A function or a class has its own binding too, and its own block uses that | node, TypeScript |
//! | N2 | A name that another block of the namespace, or an enum of the same name, exports is `N.x`, unless a nearer scope declares it | TypeScript. (node 24 leaves the name alone, so the program throws a ReferenceError) |
//! | N3 | `var N` comes with the first block, unless a function, class or enum declares `N` | node |
//! | N4 | If a declaration in the block has the name of the namespace, the parameter is `.N`: no text can say that | the block needs the object under a name that nothing hides (node renames the declaration) |

use std::collections::{HashMap, HashSet};

use oxc_allocator::{ArenaBox, ArenaVec, TakeIn};
use oxc_ast::ast::{
    ArrayAssignmentTarget, ArrayAssignmentTargetElement, ArrayPattern, ArrayPatternElement,
    AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
    AssignmentTargetPropertyProperty, AssignmentTargetRest, AssignmentTargetWithDefault,
    BindingIdentifier, BindingPattern, BindingRestElement, CallExpression, Declaration,
    ExportDeclaration, Expression, IdentifierReference, NewExpression, ObjectAssignmentTarget,
    ObjectPattern, ObjectProperty, Program, PropertyKey, SimpleAssignmentTarget, Statement,
    TSEnumDeclaration, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
    TaggedTemplateExpression, UnaryExpression, UnaryOperator, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_ast_visit::{VisitJsMut, walk_js_mut};
use oxc_semantic::{ScopeId, Scoping, SymbolFlags, SymbolId};
use oxc_span::{GetSpan, Span};

use super::build::{Build, ScopeCall, after};
use super::enums::{self, Enums, Names, Shape, Table, Value, member_read};
use super::erase::enum_of;

/// Lower what step 1 left in `program`.
pub(super) fn lower<'a>(program: &mut Program<'a>, enums: Enums<'a>, b: Build<'a>) {
    let Ok(semantic) = crate::semantic_of("", program, false) else {
        return; // Only a report is an error.
    };
    let scoping = semantic.into_scoping();
    let tables = enums.tables.iter().enumerate();
    let mut declared = Declared {
        scoping: &scoping,
        by_name: tables.map(|(i, table)| (table.declared_at, i)).collect(),
        enums,
        groups: Vec::new(),
        keys: HashMap::new(),
        bodies: HashMap::new(),
        names: HashSet::new(),
        open: Vec::new(),
        exported: false,
        b,
    };
    declared.visit_program(program);
    declared.hide();
    let mut lower = Lower {
        d: declared,
        open: Vec::new(),
        body: false,
        b,
    };
    lower.visit_program(program);
}

/// What names one namespace or enum over all its blocks.
#[derive(PartialEq, Eq, Hash)]
enum Key<'a> {
    Symbol(SymbolId),
    /// An export of a group.
    Member(usize, &'a str),
}

/// All blocks of one namespace, with the enum, function or class of the same name.
#[derive(Default)]
struct Group<'a> {
    /// The names that every block can use (N2).
    exports: HashSet<&'a str>,
    /// The table of the enum.
    table: Option<usize>,
}

/// The body of one block of a namespace or an enum.
struct Body<'a> {
    group: usize,
    scope: ScopeId,
    /// The binding of the name.
    symbol: Option<SymbolId>,
    /// The name of the parameter (N4).
    param: &'a str,
    /// The bindings of the body that live only in the object (N1). An enum: every member.
    own: HashSet<SymbolId>,
    is_enum: bool,
}

/// The first walk: every declaration.
struct Declared<'s, 'a> {
    scoping: &'s Scoping,
    enums: Enums<'a>,
    /// The tables of the enums by the start of the first name.
    by_name: HashMap<u32, usize>,
    groups: Vec<Group<'a>>,
    keys: HashMap<Key<'a>, usize>,
    /// By the start of the name of the block.
    bodies: HashMap<u32, Body<'a>>,
    /// Every name that can be an export.
    names: HashSet<&'a str>,
    /// The namespaces around the walk.
    open: Vec<u32>,
    /// The declaration that the walk enters has `export`, in a namespace.
    exported: bool,
    b: Build<'a>,
}

impl<'a> Declared<'_, 'a> {
    /// The group of the declaration of `id`.
    fn group(&mut self, id: &BindingIdentifier<'a>) -> usize {
        let exported = std::mem::replace(&mut self.exported, false);
        let holder = self.open.last().filter(|_| exported);
        let key = match (holder, id.symbol_id.get()) {
            (Some(at), _) => Key::Member(self.bodies[at].group, id.name.as_str()),
            (None, Some(symbol)) => Key::Symbol(symbol),
            (None, None) => Key::Member(usize::MAX, id.name.as_str()),
        };
        *self.keys.entry(key).or_insert_with(|| {
            self.groups.push(Group::default());
            self.groups.len() - 1
        })
    }

    fn body(&mut self, id: &BindingIdentifier<'a>, scope: Option<ScopeId>, is_enum: bool) -> usize {
        let group = self.group(id);
        let body = Body {
            group,
            scope: scope.unwrap_or_else(|| self.scoping.root_scope_id()),
            symbol: id.symbol_id.get(),
            param: id.name.as_str(),
            own: HashSet::new(),
            is_enum,
        };
        self.bodies.insert(id.span.start, body);
        group
    }

    /// `id` is an export of the namespace at `holder`. `own`: it has no other binding (N1).
    fn export(&mut self, holder: u32, id: &BindingIdentifier<'a>, own: bool) {
        let Some(body) = self.bodies.get_mut(&holder) else {
            return;
        };
        let name = id.name.as_str();
        self.names.insert(name);
        self.groups[body.group].exports.insert(name);
        if own && let Some(symbol) = id.symbol_id.get() {
            body.own.insert(symbol);
        }
    }

    fn exports(&mut self, holder: u32, declaration: &Declaration<'a>) {
        match declaration {
            Declaration::VariableDeclaration(it) => {
                for declarator in &it.declarations {
                    let ids = declarator.id.get_binding_identifiers();
                    for id in ids {
                        self.export(holder, id, true);
                    }
                }
            }
            Declaration::FunctionDeclaration(it) => {
                if let Some(id) = &it.id {
                    self.export(holder, id, false);
                }
            }
            Declaration::ClassDeclaration(it) => {
                if let Some(id) = &it.id {
                    self.export(holder, id, false);
                }
            }
            Declaration::TSEnumDeclaration(it) => {
                self.export(holder, &it.id, true);
                self.exported = true;
            }
            Declaration::TSNamespaceDeclaration(it) => {
                self.export(holder, &it.id, true);
                self.exported = true;
            }
            _ => {}
        }
    }

    /// N4: the parameter of each body that has a binding of its name in it.
    fn hide(&mut self) {
        let scopes: HashMap<ScopeId, u32> = self
            .bodies
            .iter()
            .map(|(&at, body)| (body.scope, at))
            .collect();
        for symbol in self.scoping.symbol_ids() {
            let flags = self.scoping.symbol_flags(symbol);
            if flags.contains(SymbolFlags::EnumMember) {
                continue;
            }
            let name = self.scoping.symbol_name(symbol);
            for scope in self
                .scoping
                .scope_ancestors(self.scoping.symbol_scope_id(symbol))
            {
                let Some(body) = scopes.get(&scope).and_then(|at| self.bodies.get_mut(at)) else {
                    continue;
                };
                if body.param == name {
                    self.names.insert(body.param);
                    body.param = self.b.text(&format!(".{name}"));
                }
            }
        }
    }

    /// The table of the enum that `id` reads.
    fn table_of(&self, id: &IdentifierReference<'a>) -> Option<usize> {
        let symbol = symbol_of(self.scoping, id)?;
        let at = self.scoping.symbol_span(symbol).start;
        self.by_name.get(&at).copied()
    }
}

fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    let reference = id.reference_id.get()?;
    scoping.get_reference(reference).symbol_id()
}

impl<'a> VisitJsMut<'a> for Declared<'_, 'a> {
    fn visit_ts_namespace_declaration(&mut self, it: &mut TSNamespaceDeclaration<'a>) {
        let at = it.id.span.start;
        self.body(&it.id, it.scope_id.get(), false);
        self.open.push(at);
        match &mut it.body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                self.export(at, &inner.id, true);
                self.exported = true;
                self.visit_ts_namespace_declaration(inner);
            }
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                for statement in block.body.iter_mut() {
                    if let Statement::ExportDeclaration(export) = statement {
                        self.exports(at, &export.declaration);
                    }
                    self.visit_statement(statement);
                }
            }
        }
        self.open.pop();
    }

    fn visit_ts_enum_declaration(&mut self, it: &mut TSEnumDeclaration<'a>) {
        let at = it.id.span.start;
        let group = self.body(&it.id, it.body.scope_id.get(), true);
        if let Some(block) = self.enums.blocks.get(&at) {
            let mut table = block.table;
            // The blocks of one enum in two blocks of a namespace have one table.
            match self.groups[group].table {
                Some(known) => table = known,
                None => self.groups[group].table = Some(table),
            }
            if self.enums.tables[table].later {
                let mut names = ByScope {
                    table,
                    by_name: &self.by_name,
                    scoping: self.scoping,
                };
                let values = enums::members(it, table, &mut self.enums.tables, &mut names, self.b);
                if let Some(block) = self.enums.blocks.get_mut(&at) {
                    block.values = values;
                    block.table = table;
                }
            }
            for name in it.body.members.iter() {
                if let Some(name) = enums::member_name(&name.id) {
                    self.names.insert(name);
                    self.groups[group].exports.insert(name);
                }
            }
        }
        // The initializers can hold functions with namespaces in them.
        walk_js_mut::walk_ts_enum_declaration(self, it);
    }
}

/// The names in the initializers of an enum, by the scopes of the program. (Its own members are the
/// nearest names of an initializer.)
struct ByScope<'e, 's> {
    table: usize,
    by_name: &'e HashMap<u32, usize>,
    scoping: &'s Scoping,
}

impl<'a> Names<'a> for ByScope<'_, '_> {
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
        let table = if id.name.as_str() == own.name {
            own
        } else {
            let at = self.scoping.symbol_span(symbol_of(self.scoping, id)?).start;
            &tables[*self.by_name.get(&at)?]
        };
        table.members.get(name).copied()
    }

    fn is_global(&mut self, id: &IdentifierReference<'a>) -> bool {
        symbol_of(self.scoping, id).is_none()
    }
}

/// The second walk.
struct Lower<'s, 'a> {
    d: Declared<'s, 'a>,
    /// The bodies around the walk.
    open: Vec<u32>,
    /// The next list is the body of a namespace.
    body: bool,
    b: Build<'a>,
}

impl<'a> Lower<'_, 'a> {
    /// What stands for the name `id`, if it is no binding of its own (N1, N2, N4).
    fn place(&self, id: &IdentifierReference<'a>) -> Option<Place<'a>> {
        let name = id.name.as_str();
        if self.open.is_empty() || !self.d.names.contains(name) {
            return None;
        }
        let scoping = self.d.scoping;
        let symbol = symbol_of(scoping, id);
        let scope = symbol.map(|symbol| scoping.symbol_scope_id(symbol));
        for at in self.open.iter().rev() {
            let body = &self.d.bodies[at];
            if let (Some(symbol), Some(scope)) = (symbol, scope)
                && scoping.scope_ancestors(scope).any(|s| s == body.scope)
            {
                let own = scope == body.scope && (body.is_enum || body.own.contains(&symbol));
                return own.then(|| self.export_of(body, name));
            }
            if self.d.groups[body.group].exports.contains(name) {
                return Some(self.export_of(body, name));
            }
            if symbol.is_some() && symbol == body.symbol && body.param != name {
                return Some(Place::Param(body.param));
            }
        }
        None
    }

    fn export_of(&self, body: &Body<'a>, name: &'a str) -> Place<'a> {
        let table = self.d.groups[body.group].table;
        let value = table.and_then(|table| self.d.enums.tables[table].members.get(name));
        match value {
            Some(&value) => Place::Member(body.param, name, value),
            None => Place::Member(body.param, name, Value::Unknown),
        }
    }

    // ---- Lists ----

    #[inline(never)]
    fn lower_list(&mut self, list: &mut ArenaVec<'a, Statement<'a>>, holder: Option<&'a str>) {
        let old = list.take_in(&self.b.arena);
        let mut declared = HashSet::new();
        for mut statement in old {
            if let Some(at) = enum_of(&statement).map(|it| it.id.span.start) {
                self.lower_enum(&mut statement, at, holder, &declared);
                list.push(statement);
                continue;
            }
            match statement {
                Statement::TSNamespaceDeclaration(it) => {
                    if self.needs_var(&it, &mut declared) {
                        let var = self.var(&it);
                        list.push(Statement::VariableDeclaration(var));
                    }
                    list.push(self.namespace(it, None));
                }
                Statement::ExportDeclaration(export) => {
                    self.lower_export(export, holder, list, &mut declared);
                }
                other => list.push(other),
            }
        }
    }

    fn lower_enum(
        &self,
        statement: &mut Statement<'a>,
        at: u32,
        holder: Option<&'a str>,
        declared: &HashSet<&'a str>,
    ) {
        let Some(block) = self.d.enums.blocks.get(&at) else {
            return;
        };
        let table = &self.d.enums.tables[block.table];
        let exported = matches!(statement, Statement::ExportDeclaration(_));
        let shape = match holder.filter(|_| exported) {
            Some(holder) => Shape::Member(holder),
            None if block.merged || declared.contains(table.name) => Shape::Merged,
            None if block.top => Shape::Var,
            None => Shape::Let,
        };
        let param = self.d.bodies[&at].param;
        enums::lower(statement, &block.values, param, shape, self.b);
    }

    /// `export` in the body of the namespace `holder`, or before a namespace in a module.
    fn lower_export(
        &mut self,
        mut export: ArenaBox<'a, ExportDeclaration<'a>>,
        holder: Option<&'a str>,
        list: &mut ArenaVec<'a, Statement<'a>>,
        declared: &mut HashSet<&'a str>,
    ) {
        let b = self.b;
        let Some(holder) = holder else {
            if let Declaration::TSNamespaceDeclaration(it) = &mut export.declaration {
                let it = it.take_in_box(&b.arena);
                if self.needs_var(&it, declared) {
                    export.declaration = Declaration::VariableDeclaration(self.var(&it));
                    list.push(Statement::ExportDeclaration(export));
                }
                list.push(self.namespace(it, None));
            } else {
                list.push(Statement::ExportDeclaration(export));
            }
            return;
        };
        // `N.f = f` after the declaration.
        let end = after(export.span);
        let store = |id: Option<&BindingIdentifier<'a>>| {
            id.map(|id| {
                let (at, name) = (end, id.name.as_str());
                b.statement(
                    at,
                    b.assign(at, b.target(at, holder, name), b.ident(at, name)),
                )
            })
        };
        match &mut export.declaration {
            Declaration::VariableDeclaration(it) => {
                let span = it.span;
                if let Some(values) = self.exported_values(it, holder) {
                    list.push(b.statement(span, values));
                }
            }
            Declaration::FunctionDeclaration(it) => {
                let store = store(it.id.as_ref());
                list.push(Statement::FunctionDeclaration(it.take_in_box(&b.arena)));
                list.extend(store);
            }
            Declaration::ClassDeclaration(it) => {
                let store = store(it.id.as_ref());
                list.push(Statement::ClassDeclaration(it.take_in_box(&b.arena)));
                list.extend(store);
            }
            Declaration::TSNamespaceDeclaration(it) => {
                let it = it.take_in_box(&b.arena);
                list.push(self.namespace(it, Some(holder)));
            }
            _ => {}
        }
    }

    /// N3.
    fn needs_var(&self, it: &TSNamespaceDeclaration<'a>, declared: &mut HashSet<&'a str>) -> bool {
        let other = SymbolFlags::Function | SymbolFlags::Class | SymbolFlags::Enum;
        let flags = it
            .id
            .symbol_id
            .get()
            .map(|s| self.d.scoping.symbol_flags(s));
        // An enum after the first block of the namespace finds the `var` of the namespace.
        let enum_first = flags.is_some_and(|flags| flags.intersects(SymbolFlags::Enum))
            && it.id.symbol_id.get().is_some_and(|symbol| {
                let at = self.d.scoping.symbol_span(symbol).start;
                self.d.by_name.contains_key(&at)
            });
        let has_own = flags.is_some_and(|flags| flags.intersects(other - SymbolFlags::Enum));
        !has_own && !enum_first && declared.insert(it.id.name.as_str())
    }

    /// `var N`.
    fn var(&self, it: &TSNamespaceDeclaration<'a>) -> ArenaBox<'a, VariableDeclaration<'a>> {
        let id = BindingIdentifier::new(it.id.span, it.id.name, &self.b.ast());
        self.b
            .declaration(it.id.span, VariableDeclarationKind::Var, id, None)
    }

    /// The scope function of a block and its call.
    fn namespace(
        &mut self,
        it: ArenaBox<'a, TSNamespaceDeclaration<'a>>,
        holder: Option<&'a str>,
    ) -> Statement<'a> {
        let it = it.unbox();
        let b = self.b;
        let ast = b.ast();
        let (span, id) = (it.span, it.id.span);
        let param = self.d.bodies[&id.start].param;
        let (directives, body) = match it.body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                let block = block.unbox();
                (block.directives, block.body)
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                let inner = self.namespace(inner, Some(param));
                (ArenaVec::new_in(&ast), b.vec([inner]))
            }
        };
        let argument = b.or_new_object(id, holder, it.id.name.as_str());
        let parts = ScopeCall { span, id, param };
        b.statement(span, b.scope_call(parts, directives, body, argument))
    }

    // ---- `export let { a, b: [c] } = v` is `({ a: N.a, b: [N.c] } = v)` ----

    /// `None`: no variable has a value.
    fn exported_values(
        &self,
        it: &mut VariableDeclaration<'a>,
        holder: &'a str,
    ) -> Option<Expression<'a>> {
        let b = self.b;
        let mut values = ArenaVec::new_in(&b.arena);
        for declarator in &mut it.declarations {
            if let Some(value) = declarator.init.take() {
                let pattern = declarator.id.take_in(&b.arena);
                values.push(b.assign(declarator.span, self.target(pattern, holder), value));
            }
        }
        match values.len() {
            0 | 1 => values.pop(),
            _ => Some(Expression::new_sequence_expression(
                it.span,
                values,
                &b.ast(),
            )),
        }
    }

    fn target(&self, pattern: BindingPattern<'a>, holder: &'a str) -> AssignmentTarget<'a> {
        let b = self.b;
        match pattern {
            BindingPattern::BindingIdentifier(id) => b.target(id.span, holder, id.name.as_str()),
            BindingPattern::ObjectPattern(it) => {
                AssignmentTarget::ObjectAssignmentTarget(self.object_target(it.unbox(), holder))
            }
            BindingPattern::ArrayPattern(it) => {
                AssignmentTarget::ArrayAssignmentTarget(self.array_target(it.unbox(), holder))
            }
            // A declarator has none, and `maybe_default` takes the others.
            BindingPattern::AssignmentPattern(it) => self.target(it.unbox().left, holder),
        }
    }

    fn maybe_default(
        &self,
        pattern: BindingPattern<'a>,
        holder: &'a str,
    ) -> AssignmentTargetMaybeDefault<'a> {
        match pattern {
            BindingPattern::AssignmentPattern(it) => {
                let it = it.unbox();
                let target = self.target(it.left, holder);
                let ast = self.b.ast();
                AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(
                    AssignmentTargetWithDefault::boxed(it.span, target, it.right, &ast),
                )
            }
            other => AssignmentTargetMaybeDefault::from(self.target(other, holder)),
        }
    }

    fn rest_target(
        &self,
        rest: Option<ArenaBox<'a, BindingRestElement<'a>>>,
        holder: &'a str,
    ) -> Option<ArenaBox<'a, AssignmentTargetRest<'a>>> {
        rest.map(|rest| {
            let rest = rest.unbox();
            let target = self.target(rest.argument, holder);
            AssignmentTargetRest::boxed(rest.span, target, &self.b.ast())
        })
    }

    fn object_target(
        &self,
        it: ObjectPattern<'a>,
        holder: &'a str,
    ) -> ArenaBox<'a, ObjectAssignmentTarget<'a>> {
        let ast = self.b.ast();
        let mut properties = ArenaVec::with_capacity_in(it.properties.len(), &ast);
        for property in it.properties {
            let value = self.maybe_default(property.value, holder);
            let property =
                AssignmentTargetPropertyProperty::boxed(property.span, property.key, value, &ast);
            properties.push(AssignmentTargetProperty::AssignmentTargetPropertyProperty(
                property,
            ));
        }
        let rest = self.rest_target(it.rest, holder);
        ObjectAssignmentTarget::boxed(it.span, properties, rest, &ast)
    }

    fn array_target(
        &self,
        it: ArrayPattern<'a>,
        holder: &'a str,
    ) -> ArenaBox<'a, ArrayAssignmentTarget<'a>> {
        let ast = self.b.ast();
        let mut elements = ArenaVec::with_capacity_in(it.elements.len(), &ast);
        for element in it.elements {
            elements.push(match element {
                ArrayPatternElement::Elision(it) => ArrayAssignmentTargetElement::Elision(it),
                other => match BindingPattern::try_from(other) {
                    Ok(pattern) => self.maybe_default(pattern, holder).into(),
                    Err(()) => continue,
                },
            });
        }
        let rest = self.rest_target(it.rest, holder);
        ArrayAssignmentTarget::boxed(it.span, elements, rest, &ast)
    }

    /// `it` is called, or something else that no constant can be: only the names in it.
    fn visit_place(&mut self, it: &mut Expression<'a>) {
        if member_read(it).is_some() {
            walk_js_mut::walk_expression(self, it);
        } else {
            self.visit_expression(it);
        }
    }
}

/// What stands for a name.
enum Place<'a> {
    /// `holder.name`, and the value of an enum member.
    Member(&'a str, &'a str, Value<'a>),
    /// The object of the body.
    Param(&'a str),
}

impl<'a> Place<'a> {
    fn read(self, span: Span, b: Build<'a>) -> Expression<'a> {
        match self {
            Self::Member(holder, name, value) => value
                .literal(span, b)
                .unwrap_or_else(|| b.read(span, holder, name)),
            Self::Param(name) => b.ident(span, name),
        }
    }
}

impl<'a> VisitJsMut<'a> for Lower<'_, 'a> {
    fn visit_statements(&mut self, list: &mut ArenaVec<'a, Statement<'a>>) {
        let body = std::mem::replace(&mut self.body, false);
        for statement in list.iter_mut() {
            self.visit_statement(statement);
        }
        let special = |statement: &Statement<'a>| {
            matches!(
                statement,
                Statement::TSNamespaceDeclaration(_)
                    | Statement::TSEnumDeclaration(_)
                    | Statement::ExportDeclaration(_)
            )
        };
        if list.iter().any(special) {
            let holder = self.open.last().filter(|_| body);
            let holder = holder.map(|at| self.d.bodies[at].param);
            self.lower_list(list, holder);
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &mut TSNamespaceDeclaration<'a>) {
        self.open.push(it.id.span.start);
        self.body = matches!(it.body, TSNamespaceDeclarationBody::TSModuleBlock(_));
        walk_js_mut::walk_ts_namespace_declaration_body(self, &mut it.body);
        self.open.pop();
    }

    fn visit_ts_enum_declaration(&mut self, it: &mut TSEnumDeclaration<'a>) {
        self.open.push(it.id.span.start);
        walk_js_mut::walk_ts_enum_body(self, &mut it.body);
        self.open.pop();
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Expression::Identifier(id) = it {
            if let Some(place) = self.place(id) {
                *it = place.read(id.span, self.b);
            }
            return;
        }
        if let Some((id, name)) = member_read(it)
            && let Some(table) = self.d.table_of(id)
            && let Some(value) = self.d.enums.tables[table].members.get(name)
            && let Some(constant) = value.literal(it.span(), self.b)
        {
            *it = constant;
            return;
        }
        walk_js_mut::walk_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        self.visit_place(&mut it.callee);
        self.visit_arguments(&mut it.arguments);
    }

    fn visit_new_expression(&mut self, it: &mut NewExpression<'a>) {
        self.visit_place(&mut it.callee);
        self.visit_arguments(&mut it.arguments);
    }

    fn visit_tagged_template_expression(&mut self, it: &mut TaggedTemplateExpression<'a>) {
        self.visit_place(&mut it.tag);
        self.visit_template_literal(&mut it.quasi);
    }

    fn visit_unary_expression(&mut self, it: &mut UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete {
            self.visit_place(&mut it.argument);
        } else {
            self.visit_expression(&mut it.argument);
        }
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_js_mut::walk_object_property(self, it);
        if it.shorthand && !matches!(it.value, Expression::Identifier(_)) {
            it.shorthand = false;
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
            let b = self.b;
            match self.place(id) {
                Some(Place::Member(holder, name, _)) => {
                    let object = b.ident(id.span, holder);
                    let member = b.member_box(id.span, object, name);
                    *it = SimpleAssignmentTarget::StaticMemberExpression(member);
                }
                // A store to the name of the namespace itself: its own binding.
                Some(Place::Param(_)) | None => {}
            }
            return;
        }
        walk_js_mut::walk_simple_assignment_target(self, it);
    }

    /// `({ a } = o)` with an exported `a` is `({ a: N.a } = o)`.
    fn visit_assignment_target_property(&mut self, it: &mut AssignmentTargetProperty<'a>) {
        walk_js_mut::walk_assignment_target_property(self, it);
        let AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(short) = it else {
            return;
        };
        let Some(Place::Member(holder, name, _)) = self.place(&short.binding) else {
            return;
        };
        let (b, ast) = (self.b, self.b.ast());
        let id = short.binding.span;
        let target = b.target(id, holder, name);
        let value = match short.init.take() {
            Some(init) => AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(
                AssignmentTargetWithDefault::boxed(short.span, target, init, &ast),
            ),
            None => AssignmentTargetMaybeDefault::from(target),
        };
        let key = PropertyKey::new_static_identifier(id, name, &ast);
        let property = AssignmentTargetPropertyProperty::boxed(short.span, key, value, &ast);
        *it = AssignmentTargetProperty::AssignmentTargetPropertyProperty(property);
    }
}
