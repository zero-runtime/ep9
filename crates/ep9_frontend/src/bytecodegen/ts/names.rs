//! Step 2: namespaces, and the enums that need the scopes of the program. Only a program that has
//! one of them runs it: oxc_semantic over the program of step 1, one walk that reads the
//! declarations, one for the constants of the enums that step 1 left, and one that lowers them.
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
//! | N1 | An exported variable, enum, namespace or `import x =` lives only in the object: every use is `N.x`. An exported function or class has its own binding too, also with a namespace of its name, and its own block uses that | node, TypeScript |
//! | N2 | A name that another block of the namespace exports is `N.x`, and one that another block of the enum has is `E.x`, unless a nearer scope declares it. The members of an enum are no names in a namespace of the same name, nor the other way round. So a constant is that of the enum that `N.x` is | TypeScript. (node 24 leaves the name alone, so the program throws a ReferenceError) |
//! | N3 | `var N` comes with the first block, unless a function, class or enum declares `N` | node |
//! | N4 | If a declaration in the block has the name of the namespace, the parameter is `.N.57`, where 57 is the place of the block: no text can say that, and no other block has it | the block needs the object under a name that nothing hides (node renames the declaration) |
//! | N5 | In its own block, the name of a namespace or an enum is the parameter, also in a store and also if the declaration is an export (N1) | TypeScript |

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
    let constants = enums.tables.iter().any(|table| table.later);
    let mut declared = Declared {
        scoping: &scoping,
        by_name: tables.map(|(i, table)| (table.declared_at, i)).collect(),
        enum_names: enums.tables.iter().map(|table| table.name).collect(),
        enums,
        groups: Vec::new(),
        keys: HashMap::new(),
        bodies: HashMap::new(),
        own: HashSet::new(),
        bound: HashSet::new(),
        names: HashMap::new(),
        open: Vec::new(),
        exported: false,
        b,
    };
    declared.visit_program(program);
    declared.hide();
    if constants {
        let mut constants = Constants {
            d: &mut declared,
            open: Vec::new(),
            known: HashSet::new(),
        };
        constants.visit_program(program);
    }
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

/// All blocks of one namespace, with the enum, function or class of the same name: the table of the
/// enum.
type Group = Option<usize>;

/// The body of one block of a namespace or an enum.
#[derive(Clone, Copy)]
struct Body<'a> {
    name: &'a str,
    group: usize,
    scope: ScopeId,
    /// The binding of the name.
    symbol: Option<SymbolId>,
    /// The name of the parameter (N4).
    param: &'a str,
    is_enum: bool,
}

/// Where a name is that is no binding of its own.
enum Found<'a> {
    /// In the object of the body.
    Member(Body<'a>),
    /// It is the name of the body, which is the parameter there (N5).
    Name(Body<'a>),
}

/// The first walk: every declaration.
struct Declared<'s, 'a> {
    scoping: &'s Scoping,
    enums: Enums<'a>,
    /// The tables of the enums by the start of the first name.
    by_name: HashMap<u32, usize>,
    /// The names of all enums: a quick no for the other names.
    enum_names: HashSet<&'a str>,
    groups: Vec<Group>,
    keys: HashMap<Key<'a>, usize>,
    /// By the start of the name of the block.
    bodies: HashMap<u32, Body<'a>>,
    /// The bindings of a namespace that live only in the object (N1).
    own: HashSet<SymbolId>,
    /// The exported functions and classes, which have a binding too.
    bound: HashSet<SymbolId>,
    /// Every name that can stand for something else, with the groups that have it (N2): an export of the
    /// namespace (false) or a member of the enum (true). Sorted by [`Declared::hide`].
    names: HashMap<&'a str, Vec<(usize, bool)>>,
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
            self.groups.push(None);
            self.groups.len() - 1
        })
    }

    fn body(&mut self, id: &BindingIdentifier<'a>, scope: Option<ScopeId>, is_enum: bool) -> usize {
        let group = self.group(id);
        let body = Body {
            name: id.name.as_str(),
            group,
            scope: scope.unwrap_or_else(|| self.scoping.root_scope_id()),
            symbol: id.symbol_id.get(),
            param: id.name.as_str(),
            is_enum,
        };
        self.bodies.insert(id.span.start, body);
        group
    }

    /// `id` is an export of the namespace at `holder`. `own`: this declaration gives it no other
    /// binding (N1).
    fn export(&mut self, holder: u32, id: &BindingIdentifier<'a>, own: bool) {
        let Some(body) = self.bodies.get(&holder) else {
            return;
        };
        let groups = self.names.entry(id.name.as_str()).or_default();
        groups.push((body.group, false));
        if let Some(symbol) = id.symbol_id.get() {
            if own { &mut self.own } else { &mut self.bound }.insert(symbol);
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

    /// The end of the first walk. N4: the parameter of each body that has a binding of its name in it.
    fn hide(&mut self) {
        self.own.retain(|symbol| !self.bound.contains(symbol));
        let bodies = self.bodies.iter();
        let scopes: HashMap<ScopeId, u32> = bodies.map(|(&at, body)| (body.scope, at)).collect();
        let names: HashSet<&str> = self.bodies.values().map(|body| body.name).collect();
        for symbol in self.scoping.symbol_ids() {
            let name = self.scoping.symbol_name(symbol);
            let flags = self.scoping.symbol_flags(symbol);
            if !names.contains(name) || flags.contains(SymbolFlags::EnumMember) {
                continue;
            }
            for scope in self
                .scoping
                .scope_ancestors(self.scoping.symbol_scope_id(symbol))
            {
                let Some(&at) = scopes.get(&scope) else {
                    continue;
                };
                let Some(body) = self.bodies.get_mut(&at).filter(|body| body.name == name) else {
                    continue;
                };
                if body.param != name {
                    // The walk that came here went on to the bodies around it.
                    break;
                }
                self.names.entry(body.name).or_default();
                body.param = self.b.text(&format!(".{name}.{at}"));
            }
        }
        for groups in self.names.values_mut() {
            groups.sort_unstable();
            groups.dedup();
        }
    }

    /// Where `id` is, in the bodies `open`, if it is no binding of its own (N1, N2, N5).
    fn find(&self, open: &[Body<'a>], id: &IdentifierReference<'a>) -> Option<Found<'a>> {
        if open.is_empty() {
            return None;
        }
        let groups = self.names.get(id.name.as_str())?;
        let symbol = symbol_of(self.scoping, id);
        let scope = symbol.map(|symbol| self.scoping.symbol_scope_id(symbol));
        // Only numbers here: a hostile text can have thousands of open bodies.
        for body in open.iter().rev() {
            // `scope` and the scope of the body are both around `id`, and the outer one of two such
            // scopes has the smaller number: oxc_semantic counts them on the way in.
            if let (Some(symbol), Some(scope)) = (symbol, scope)
                && scope.index() >= body.scope.index()
            {
                let own = scope == body.scope && (body.is_enum || self.own.contains(&symbol));
                return own.then_some(Found::Member(*body));
            }
            if groups.binary_search(&(body.group, body.is_enum)).is_ok() {
                return Some(Found::Member(*body));
            }
            if symbol.is_some() && symbol == body.symbol {
                return Some(Found::Name(*body));
            }
        }
        None
    }

    /// The table of the enum that `id` is in the bodies `open`.
    fn table_of(&self, open: &[Body<'a>], id: &IdentifierReference<'a>) -> Option<usize> {
        let name = id.name.as_str();
        if !self.enum_names.contains(name) {
            return None;
        }
        let key = match self.find(open, id) {
            Some(Found::Name(body)) => return self.groups[body.group],
            // A member of an enum is no enum.
            Some(Found::Member(body)) if body.is_enum => return None,
            Some(Found::Member(body)) => Key::Member(body.group, name),
            None => Key::Symbol(symbol_of(self.scoping, id)?),
        };
        match (self.keys.get(&key), key) {
            (Some(&group), _) => self.groups[group],
            // An enum that step 1 lowered.
            (None, Key::Symbol(symbol)) => {
                let at = self.scoping.symbol_span(symbol).start;
                self.by_name.get(&at).copied()
            }
            (None, Key::Member(..)) => None,
        }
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
        if let Some(block) = self.enums.blocks.get_mut(&at) {
            // The blocks of one enum in two blocks of a namespace have one table.
            let table = *self.groups[group].get_or_insert(block.table);
            block.table = table;
            for name in it.body.members.iter() {
                if let Some(name) = enums::member_name(&name.id) {
                    self.names.entry(name).or_default().push((group, true));
                }
            }
        }
        // The initializers can hold functions with namespaces in them.
        walk_js_mut::walk_ts_enum_declaration(self, it);
    }
}

/// The walk for the constants of the enums that step 1 left, in the order of the text. All declarations
/// are known: an initializer can read an enum that another block exports (N2).
struct Constants<'d, 's, 'a> {
    d: &'d mut Declared<'s, 'a>,
    /// The bodies around the walk.
    open: Vec<Body<'a>>,
    /// The tables that have the values of this walk.
    known: HashSet<usize>,
}

impl<'a> VisitJsMut<'a> for Constants<'_, '_, 'a> {
    fn visit_ts_namespace_declaration(&mut self, it: &mut TSNamespaceDeclaration<'a>) {
        self.open.push(self.d.bodies[&it.id.span.start]);
        walk_js_mut::walk_ts_namespace_declaration_body(self, &mut it.body);
        self.open.pop();
    }

    fn visit_ts_enum_declaration(&mut self, it: &mut TSEnumDeclaration<'a>) {
        let at = it.id.span.start;
        self.open.push(self.d.bodies[&at]);
        // The names read the declarations, not the tables.
        let mut tables = std::mem::take(&mut self.d.enums.tables);
        let table = self.d.enums.blocks.get(&at).map(|block| block.table);
        if let Some(table) = table.filter(|&table| tables[table].later) {
            if self.known.insert(table) {
                // What step 1 knew: a member that stands later is not known yet.
                tables[table].members.clear();
            }
            let mut names = ByScope {
                table,
                d: &*self.d,
                open: &self.open,
            };
            let values = enums::members(it, table, &mut tables, &mut names, self.d.b);
            if let Some(block) = self.d.enums.blocks.get_mut(&at) {
                block.values = values;
            }
        }
        self.d.enums.tables = tables;
        // The initializers can hold functions with enums in them.
        walk_js_mut::walk_ts_enum_body(self, &mut it.body);
        self.open.pop();
    }
}

/// The names in the initializers of an enum, by the scopes of the program. (Its own members are the
/// nearest names of an initializer.)
struct ByScope<'e, 's, 'a> {
    table: usize,
    d: &'e Declared<'s, 'a>,
    /// The enum and the bodies around it.
    open: &'e [Body<'a>],
}

impl<'a> Names<'a> for ByScope<'_, '_, 'a> {
    fn member(&mut self, tables: &[Table<'a>], id: &IdentifierReference<'a>) -> Option<Value<'a>> {
        tables[self.table].members.get(id.name.as_str()).copied()
    }

    fn of_enum(
        &mut self,
        tables: &[Table<'a>],
        id: &IdentifierReference<'a>,
        name: &str,
    ) -> Option<Value<'a>> {
        if tables[self.table].members.contains_key(id.name.as_str()) {
            return None;
        }
        let table = self.d.table_of(self.open, id)?;
        tables[table].members.get(name).copied()
    }

    fn is_global(&mut self, id: &IdentifierReference<'a>) -> bool {
        symbol_of(self.d.scoping, id).is_none() && self.d.find(self.open, id).is_none()
    }
}

/// The last walk.
struct Lower<'s, 'a> {
    d: Declared<'s, 'a>,
    /// The bodies around the walk.
    open: Vec<Body<'a>>,
    /// The next list is the body of a namespace.
    body: bool,
    b: Build<'a>,
}

impl<'a> Lower<'_, 'a> {
    /// What stands for the name `id`, if it is no binding of its own (N1, N2, N4).
    fn place(&self, id: &IdentifierReference<'a>) -> Option<Place<'a>> {
        match self.d.find(&self.open, id)? {
            Found::Member(body) => Some(Place::Member(body.param, id.name.as_str())),
            Found::Name(body) => (body.param != body.name).then_some(Place::Param(body.param)),
        }
    }

    /// The walk is in an initializer of the enum with the table `table` (E8).
    fn in_enum(&self, table: usize) -> bool {
        let mut open = self.open.iter();
        open.any(|body| body.is_enum && self.d.groups[body.group] == Some(table))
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

    /// `it` is called, or something else that no constant can be (E5): only the names in it.
    fn visit_place(&mut self, mut it: &mut Expression<'a>) {
        while let Expression::ParenthesizedExpression(inner) = it {
            it = &mut inner.expression;
        }
        if member_read(it).is_some() {
            walk_js_mut::walk_expression(self, it);
        } else {
            self.visit_expression(it);
        }
    }
}

/// What stands for a name.
enum Place<'a> {
    /// `holder.name`.
    Member(&'a str, &'a str),
    /// The object of the body.
    Param(&'a str),
}

impl<'a> Place<'a> {
    fn read(self, span: Span, b: Build<'a>) -> Expression<'a> {
        match self {
            Self::Member(holder, name) => b.read(span, holder, name),
            Self::Param(name) => b.ident(span, name),
        }
    }

    fn target(self, span: Span, b: Build<'a>) -> SimpleAssignmentTarget<'a> {
        match self {
            Self::Member(holder, name) => {
                let member = b.member_box(span, b.ident(span, holder), name);
                SimpleAssignmentTarget::StaticMemberExpression(member)
            }
            Self::Param(name) => {
                let id = IdentifierReference::boxed(span, name, &b.ast());
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
            }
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
            let holder = holder.map(|body| body.param);
            self.lower_list(list, holder);
        }
    }

    fn visit_ts_namespace_declaration(&mut self, it: &mut TSNamespaceDeclaration<'a>) {
        self.open.push(self.d.bodies[&it.id.span.start]);
        self.body = matches!(it.body, TSNamespaceDeclarationBody::TSModuleBlock(_));
        walk_js_mut::walk_ts_namespace_declaration_body(self, &mut it.body);
        self.open.pop();
    }

    fn visit_ts_enum_declaration(&mut self, it: &mut TSEnumDeclaration<'a>) {
        self.open.push(self.d.bodies[&it.id.span.start]);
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
            && let Some(table) = self.d.table_of(&self.open, id)
            && let Some(value) = self.d.enums.tables[table].members.get(name)
            && let Some(constant) = value.literal(it.span(), self.b)
            && !self.in_enum(table)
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
            if let Some(place) = self.place(id) {
                *it = place.target(id.span, self.b);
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
        let Some(place) = self.place(&short.binding) else {
            return;
        };
        let ast = self.b.ast();
        let (id, name) = (short.binding.span, short.binding.name.as_str());
        let target = AssignmentTarget::from(place.target(id, self.b));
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
