//! Scope pass step 1: one walk over the AST collects scopes, bindings, references and direct
//! eval sites. Every recursion cycle passes through `visit_expression`, `visit_statement`,
//! `visit_assignment_target` or `decl_pattern`, and each of them checks the depth (layer 3).

use std::cell::Cell;
use std::collections::HashSet;
use std::hash::RandomState;

use ep9_bytecode::intern::{HashKeys, IdMap};
use ep9_mem::{AMap, AVec, Arena};
use oxc_ast::ast::BlockStatement;
use oxc_ast::ast::{
    ArrayPatternElement, ArrowFunctionExpression, AssignmentTarget, BindingIdentifier,
    BindingPattern, CallExpression, CatchClause, Class, ClassElement, ClassHeritage, ClassType,
    ExportAllDeclaration, ExportDeclaration, ExportDefaultDeclaration,
    ExportDefaultDeclarationKind, ExportFromDeclaration, ExportNamedDeclaration, Expression,
    ForInStatement, ForOfStatement, ForStatement, ForStatementInit, ForStatementLeft,
    FormalParameters, Function, FunctionType, IdentifierReference, IfStatement, ImportDeclaration,
    ImportDeclarationSpecifier, MethodDefinitionKind, ModuleExportName, NewTarget,
    ObjectMethodKind, ObjectMethodProperty, PrivateFieldExpression, PrivateInExpression, Program,
    PropertyKey, Statement, Super, SwitchStatement, TSInstantiationExpression, ThisExpression,
    VariableDeclaration, VariableDeclarationKind, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{ReferenceId, ScopeFlags, Scoping};
use oxc_span::{GetSpan, Span};

use super::names::{NameIndex, Names};
use super::outer::{One, Outer};
use super::redeclare::Conflicts;
use super::{
    Binding, BindingId, BindingKind, BindingList, BindingLocation, ClassInfo, ContextReason,
    FunctionId, FunctionInfo, FunctionKind, ImplicitRef, NONE, NameId, Param, ParamList,
    PerIteration, PrivateKind, RefId, RefKind, Reference, Resolution, ScopeAnalysis, ScopeId,
    ScopeInfo, ScopeKind, bytes_of,
};
use crate::ByteSpan;
use crate::buffers::{PVec, pvec, pvec_filled, pvec_reserve, release_pool};
use crate::recognize::{self, Skipped};

/// A direct `eval(...)` call.
#[derive(Clone, Copy)]
pub(super) struct EvalSite {
    pub(super) scope: ScopeId,
    pub(super) function: FunctionId,
    /// The scope that receives `var` declarations of sloppy eval code.
    pub(super) var_scope: ScopeId,
    /// The eval code is strict (the caller is strict).
    pub(super) strict: bool,
}

/// Build-time data per scope.
#[derive(Debug, Default)]
pub(super) struct ScopeExtra {
    /// A catch scope with a destructuring parameter (Annex B.3.4 does not apply).
    pub(super) catch_pattern: bool,
}

/// Build-time data per function.
#[derive(Debug, Default)]
pub(super) struct FunctionExtra {
    /// Sloppy plain function declarations in blocks: Annex B.3.2 candidates.
    pub(super) block_functions: Vec<BindingId>,
    /// The first entry of the function in [`Builder::param_ends`].
    pub(super) param_base: usize,
    /// ECMA-262 FunctionDeclarationInstantiation `argumentsObjectNeeded`, before use.
    pub(super) arguments_needed: bool,
    /// A `var arguments` in the function scope: it holds the arguments object.
    pub(super) arguments_var: Option<BindingId>,
    /// When the closure of the function is made.
    pub(super) made: Made,
}

/// When the closure of a function is made (the hole check rule in `resolve.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Made {
    /// Where the function stands.
    #[default]
    InPlace,
    /// A declaration: at the entry of the scope around it.
    AtScopeEntry,
    /// A method, a constructor or an initializer of a class: where it stands, and nothing can
    /// call it before the class has its name.
    ByClass,
}

/// The tables of a [`Builder`] that the analysis does not need: nothing is in them between two
/// analyses. Only their buffers go from one to the next, with the analysis
/// ([`ScopeAnalysis::cleared`]).
#[derive(Debug)]
pub(super) struct Tables {
    name_ids: NameIndex,
    fn_extra: PVec<FunctionExtra>,
    scope_extra: PVec<ScopeExtra>,
    binding_names: PVec<NameId>,
    declared: IdMap,
    param_ends: Vec<(BindingId, u32)>,
    open_params: Vec<Param>,
    decls: PVec<u32>,
    param_slots: PVec<u32>,
}

impl Default for Tables {
    fn default() -> Self {
        Self {
            name_ids: NameIndex::default(),
            fn_extra: pvec(),
            scope_extra: pvec(),
            binding_names: pvec(),
            declared: IdMap::default(),
            param_ends: Vec::new(),
            open_params: Vec::new(),
            decls: pvec(),
            param_slots: pvec(),
        }
    }
}

impl Tables {
    pub(super) fn release_pool(&mut self) {
        self.name_ids.release_pool();
        release_pool(&mut self.fn_extra);
        release_pool(&mut self.scope_extra);
        release_pool(&mut self.binding_names);
        self.declared.release_pool();
        self.param_ends.clear();
        self.open_params.clear();
        release_pool(&mut self.decls);
        release_pool(&mut self.param_slots);
    }

    #[cfg(test)]
    pub(super) fn with_room(bytes: usize) -> Self {
        Self {
            decls: Vec::with_capacity_in(bytes / size_of::<u32>(), ep9_mem::HugeParseBlocks),
            ..Self::default()
        }
    }

    pub(super) fn buffer_bytes(&self) -> usize {
        self.name_ids.buffer_bytes()
            + bytes_of(&self.fn_extra)
            + bytes_of(&self.scope_extra)
            + bytes_of(&self.binding_names)
            + self.declared.buffer_bytes()
            + bytes_of(&self.param_ends)
            + bytes_of(&self.open_params)
            + bytes_of(&self.decls)
            + bytes_of(&self.param_slots)
    }
}

/// They hold nothing, so an analysis does not depend on them: a copy has none, and all are equal.
impl Clone for Tables {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Tables {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Tables {}

#[derive(Clone, Copy)]
enum Decl {
    /// `var`: hoisted to the var scope. `assign`: the declarator writes a value.
    Var { assign: bool },
    /// `let`, `const`, `using`: in the current scope, initialized at `init_pos`.
    Lexical { kind: BindingKind, init_pos: u32 },
    /// A formal parameter that ends at `end`.
    Param { end: u32 },
    /// A catch parameter.
    Catch,
}

/// Up to this many bindings a scope finds a name by a look at each of them.
const FEW_NAMES: usize = 8;

/// The key of a name of a scope in [`Builder::declared`].
fn declared_key(scope: ScopeId, name: NameId) -> u64 {
    u64::from(scope.0) << 32 | u64::from(name.0)
}

/// Walk state saved around a function.
struct Saved {
    scope: ScopeId,
    function: FunctionId,
    var_scope: ScopeId,
    strict: bool,
}

/// The place of its scope id in an oxc node.
type OxcScope = Cell<Option<oxc_semantic::ScopeId>>;

pub(super) struct Builder<'a, 'ar> {
    /// Ephemeral scratch arena for this scope pass (`buffers::with_compile_arena`).
    pub(super) arena: &'ar Arena,
    /// As in [`Builder::new`].
    pub(super) ids: Option<&'a Scoping>,
    module: bool,
    pub(super) names: Names,
    /// The ids of [`Builder::name`].
    name_ids: NameIndex,
    /// Never iterated (H2). The keys are texts of the source, so the hash is keyed.
    private_ids: AMap<'ar, &'a str, NameId, HashKeys>,
    pub(super) functions: PVec<FunctionInfo>,
    pub(super) fn_extra: PVec<FunctionExtra>,
    pub(super) scopes: PVec<ScopeInfo>,
    pub(super) scope_extra: PVec<ScopeExtra>,
    pub(super) bindings: PVec<Binding>,
    /// Per binding: its name again, next to each other for [`Builder::own`].
    binding_names: PVec<NameId>,
    /// The first binding of each name, for the scopes with more than [`FEW_NAMES`] bindings
    /// ([`declared_key`]).
    declared: IdMap,
    /// The parameter bindings of the functions that the walk is in, with the end of their
    /// `FormalParameter` (TDZ for non-simple lists). A function takes its own away when the walk
    /// leaves it (`finish_function`).
    pub(super) param_ends: Vec<(BindingId, u32)>,
    /// The parameter lists that the walk is in: a default value can hold a function.
    open_params: Vec<Param>,
    /// The parameter lists of the functions, one after the other ([`ParamList`]).
    pub(super) params: PVec<Param>,
    /// [`Builder::allocate`]: per binding, its place in a simple parameter list, or [`NONE`].
    pub(super) param_slots: PVec<u32>,
    /// [`ScopeAnalysis::depths`].
    pub(super) depths: PVec<u32>,
    /// Number of declarations per binding (sloppy duplicates share one binding).
    pub(super) decls: PVec<u32>,
    pub(super) references: PVec<Reference>,
    pub(super) eval_sites: AVec<'ar, EvalSite>,
    by_oxc_reference: PVec<u32>,
    by_oxc_scope: PVec<u32>,
    declared_at: PVec<(u32, BindingId)>,
    implicit: PVec<(u32, ImplicitRef, RefId)>,
    function_at: PVec<(u32, FunctionId)>,
    synthetic_blocks: Vec<(u32, ScopeId)>,
    /// The class scopes whose heritage the walk is in, outermost first. A class's heritage
    /// runs with the outer PrivateEnvironment (ECMA-262 §15.7.14 ClassDefinitionEvaluation
    /// step 8), so a `#x` there must not see these classes' private names. Kept across nested
    /// functions and class bodies: everything inside the heritage is outside the class's
    /// PrivateEnvironment.
    heritage_of: AVec<'ar, ScopeId>,
    /// Private name references made inside a heritage, with the class scopes whose bindings
    /// resolution skips (a copy of `heritage_of`). Never iterated (H2).
    pub(super) private_skips: AMap<'ar, RefId, &'ar [ScopeId], RandomState>,
    /// (CX2-E9-1) What [`FindDirectEval`] found in each heritage expression it walked, by the
    /// expression's span, so each heritage inside another is walked once in all, not once per
    /// class around it. Never iterated (H2).
    heritage_walks: AMap<'ar, (u32, u32), HeritageWalk, RandomState>,
    pub(super) n_this: NameId,
    pub(super) n_new_target: NameId,
    pub(super) n_home_object: NameId,
    pub(super) n_callee: NameId,
    pub(super) n_arguments: NameId,
    pub(super) n_eval_ext: NameId,
    n_default: NameId,
    cur_scope: ScopeId,
    cur_fn: FunctionId,
    var_scope: ScopeId,
    pub(super) strict: bool,
    exporting: bool,
    pattern_expressions: bool,
    /// The facts of the blank function bodies of a skeleton text ([`Builder::skipped_body`]).
    skipped: Option<&'a Skipped<'a>>,
    /// The scopes of [`Builder::outer_scopes`]: their bindings have their places.
    pub(super) outer_count: usize,
    /// Function 1 is a declaration that the text has as an expression: it binds no name.
    pub(super) one_is_declared: bool,
    depth: u32,
    cap: u32,
    /// Where the walk stopped, and why: true = the layer-1 backstop (StackLimit), false = the cap.
    pub(super) too_deep: Option<(u32, bool)>,
    /// The declarations of one name that may not stand together (`redeclare.rs`).
    pub(super) conflicts: Conflicts<'ar>,
}

impl<'a, 'ar> Builder<'a, 'ar> {
    /// `ids`: the result of `oxc_semantic`, which gave the nodes their ids. Without it, the walk
    /// gives each node with a scope or a reference its id in the analysis
    /// ([`ScopeAnalysis::reference`], [`ScopeAnalysis::scope_for`]): for a text that has no error
    /// of `oxc_semantic`. Then the walk does not know what a reference reads or writes, and
    /// BytecodeGen does not ask: each one is a read, as those of [`Builder::skipped_body`].
    /// `buffers`: [`ScopeAnalysis::cleared`]. The analysis has them, and does not depend on them.
    pub(super) fn new(
        arena: &'ar Arena,
        ids: Option<&'a Scoping>,
        module: bool,
        cap: u32,
        skipped: Option<&'a Skipped<'a>>,
        buffers: ScopeAnalysis,
    ) -> Self {
        // The numbers of scopes, names and references, or room for a short function (or a large
        // skeleton whose skipped-function count is already known).
        let skipped_fns = skipped.map_or(0, Skipped::count);
        let (scopes, symbols, references, functions) = match ids {
            Some(ids) => {
                let (s, sym, r) = (ids.scopes_len(), ids.symbols_len(), ids.references_len());
                (s, sym, r, s * 3 / 4)
            }
            None if skipped_fns > 16 => (
                skipped_fns * 2 + 16,
                skipped_fns * 2 + 32,
                skipped_fns * 2 + 64,
                skipped_fns + 16,
            ),
            None => (16, 32, 64, 0),
        };
        let oxc = |n: usize| if ids.is_some() { n } else { 0 };
        // The walk makes more of each than `oxc_semantic` counts (`this`, the initializer of a `var`,
        // the scopes of a class): in large libraries 0 to 20% more scopes, 0 to 50% more names and 1
        // to 60% more references. Room that stays empty takes no page of a large table.
        let (all_scopes, all_symbols) = (scopes + scopes / 4, symbols + symbols / 2);
        let all_references = references + references / 2;
        fn with_room<T>(mut buffer: PVec<T>, n: usize) -> PVec<T> {
            debug_assert!(buffer.is_empty());
            pvec_reserve(&mut buffer, n);
            buffer
        }
        let mut tables = buffers.tables;
        let mut names = buffers.names;
        // Many bindings have the name of another one.
        tables.name_ids.try_reserve((symbols / 2).min(65_536));
        if symbols > 256 {
            names.reserve(symbols / 2);
        }
        // Cap speculative param and nested-var buffers and reserve fallibly so inputs with many
        // small lexical blocks (0 functions / 0 nested vars) never commit megabytes up front.
        const SPECULATIVE_CAP: usize = 65_536;
        let params_cap = if (ids.is_some() && symbols > 64) || skipped_fns > 16 {
            (functions * 2).max(symbols / 2).min(SPECULATIVE_CAP)
        } else {
            0
        };
        let nested_vars_cap = if ids.is_some() && symbols > 256 {
            (symbols / 4).min(SPECULATIVE_CAP)
        } else {
            0
        };
        let mut builder = Self {
            arena,
            ids,
            module,
            names,
            name_ids: tables.name_ids,
            private_ids: AMap::with_hasher_in(HashKeys::default(), arena),
            functions: with_room(buffers.functions, functions),
            fn_extra: with_room(tables.fn_extra, functions),
            scopes: with_room(buffers.scopes, all_scopes),
            scope_extra: with_room(tables.scope_extra, all_scopes),
            bindings: with_room(buffers.bindings, all_symbols),
            binding_names: with_room(tables.binding_names, all_symbols),
            declared: tables.declared,
            param_ends: tables.param_ends,
            open_params: tables.open_params,
            params: with_room(buffers.params, params_cap),
            param_slots: tables.param_slots,
            depths: buffers.depths,
            decls: with_room(tables.decls, all_symbols),
            references: with_room(buffers.references, all_references),
            eval_sites: Vec::new_in(arena),
            by_oxc_reference: pvec_filled(NONE, oxc(references)),
            by_oxc_scope: pvec_filled(NONE, oxc(scopes)),
            declared_at: with_room(buffers.declared_at, symbols),
            implicit: if references > 64 {
                with_room(buffers.implicit, oxc(references / 4))
            } else {
                buffers.implicit
            },
            function_at: with_room(buffers.function_at, functions),
            synthetic_blocks: buffers.synthetic_blocks,
            heritage_of: Vec::new_in(arena),
            private_skips: AMap::with_hasher_in(RandomState::new(), arena),
            heritage_walks: AMap::with_hasher_in(RandomState::new(), arena),
            n_this: NameId(0),
            n_new_target: NameId(0),
            n_home_object: NameId(0),
            n_callee: NameId(0),
            n_arguments: NameId(0),
            n_eval_ext: NameId(0),
            n_default: NameId(0),
            cur_scope: ScopeId(0),
            cur_fn: FunctionId(0),
            var_scope: ScopeId(0),
            strict: false,
            exporting: false,
            pattern_expressions: false,
            skipped,
            outer_count: 0,
            one_is_declared: false,
            depth: 0,
            cap,
            too_deep: None,
            conflicts: Conflicts::new(arena, nested_vars_cap),
        };
        // Fixed names first, so their ids do not depend on the source.
        builder.n_this = builder.name("this");
        builder.n_new_target = builder.name("new.target");
        builder.n_home_object = builder.name(".home_object");
        builder.n_callee = builder.name(".callee");
        builder.n_arguments = builder.name("arguments");
        builder.n_default = builder.name("*default*");
        builder.n_eval_ext = builder.name(ep9_bytecode::EVAL_EXT_BINDING);
        builder
    }

    pub(super) fn collect(&mut self, program: &Program<'a>) {
        self.visit_program(program);
        self.end_nested_vars();
    }

    /// The scopes around one function, all of them of function 0 (`scope/outer.rs`). The walk
    /// then stands in the innermost one.
    pub(super) fn outer_scopes(&mut self, outer: &Outer) {
        self.outer_count = outer.scopes.len();
        let none = Span::empty(0);
        let id = FunctionId(0);
        for (i, s) in outer.scopes.iter().enumerate() {
            let parent = i.checked_sub(1).map(ScopeId::of);
            let scope = self.new_scope(s.kind, parent, id, none, s.strict, None);
            let info = &mut self.scopes[scope.index()];
            info.sloppy_eval = s.sloppy_eval;
            info.parameter_env = s.parameter_env;
            info.needs_context = s.needs_context;
            for slot in outer.slots(s) {
                let name = self.name(slot.name);
                let b = self.declare(scope, name, slot.kind, None);
                let binding = &mut self.bindings[b.index()];
                binding.tdz = slot.tdz;
                binding.captured = true;
                binding.referenced = true;
                let lexical = binding.kind.has_tdz();
                binding.location = match s.kind {
                    ScopeKind::Script if lexical => BindingLocation::GlobalLexical,
                    ScopeKind::Script => BindingLocation::Global,
                    _ => BindingLocation::Context {
                        scope,
                        slot: slot.index,
                    },
                };
                binding.context_reason = match binding.location {
                    BindingLocation::Context { .. } => Some(ContextReason::Captured),
                    _ => None,
                };
            }
            if s.kind == ScopeKind::Module {
                for (name, kind, tdz) in outer.cell_names() {
                    let name = self.name(name);
                    let b = self.declare(scope, name, kind, None);
                    let binding = &mut self.bindings[b.index()];
                    binding.tdz = tdz;
                    binding.captured = true;
                    binding.referenced = true;
                    binding.location = BindingLocation::Module;
                }
            }
        }
        let kind = if outer.this_has_tdz {
            FunctionKind::DerivedConstructor
        } else {
            FunctionKind::Script
        };
        self.new_function(id, kind, none, outer.strict, None, ScopeId(0), None);
        // What an arrow function has of the function around it: the nearest slot.
        let nearest = |b: &Self, name| {
            let scopes = (0..outer.scopes.len()).rev().map(ScopeId::of);
            scopes.into_iter().find_map(|s| b.own(s, name))
        };
        let (this, new_target, home_object, callee) = (
            nearest(self, self.n_this),
            nearest(self, self.n_new_target),
            nearest(self, self.n_home_object),
            nearest(self, self.n_callee),
        );
        let info = &mut self.functions[0];
        info.this = this;
        info.new_target = new_target;
        info.home_object = home_object;
        info.callee = callee;
        self.cur_fn = id;
        self.cur_scope = ScopeId::of(outer.scopes.len() - 1);
        self.var_scope = self.cur_scope;
        self.strict = outer.scopes.last().is_some_and(|s| s.strict);
    }

    /// The walk over the one function, which gets the id 1.
    pub(super) fn one(&mut self, one: One<'a>) {
        match one {
            One::Function(it, kind) => self.function(it, kind, false),
            One::Arrow(it) => self.visit_arrow_function_expression(it),
        }
        self.end_nested_vars();
    }

    pub(super) fn finish(mut self) -> ScopeAnalysis {
        self.declared_at.sort_by_key(|&(start, _)| start);
        self.declared_at.dedup_by_key(|&mut (start, _)| start);
        self.implicit.sort_by_key(|&(start, kind, _)| (start, kind));
        self.function_at.sort_by_key(|&(start, _)| start);
        self.synthetic_blocks.sort_by_key(|&(start, _)| start);
        // The jobs with ids of their own are the small ones, whose buffers are kept (`buffers.rs`).
        // In a large one the generator needs the memory.
        let tables = if self.ids.is_none() {
            let mut tables = Tables {
                name_ids: self.name_ids,
                fn_extra: self.fn_extra,
                scope_extra: self.scope_extra,
                binding_names: self.binding_names,
                declared: self.declared,
                param_ends: self.param_ends,
                open_params: self.open_params,
                decls: self.decls,
                param_slots: self.param_slots,
            };
            tables.release_pool();
            tables
        } else {
            Tables::default()
        };
        ScopeAnalysis {
            names: self.names,
            functions: self.functions,
            params: self.params,
            depths: self.depths,
            tables,
            scopes: self.scopes,
            bindings: self.bindings,
            references: self.references,
            by_oxc_reference: self.by_oxc_reference,
            by_oxc_scope: self.by_oxc_scope,
            own_ids: self.ids.is_none(),
            declared_at: self.declared_at,
            implicit: self.implicit,
            function_at: self.function_at,
            synthetic_blocks: self.synthetic_blocks,
            ..ScopeAnalysis::default()
        }
    }

    /// The id of a name that the walk has met.
    pub(super) fn name_id(&self, text: &str) -> Option<NameId> {
        self.name_ids.find(&self.names, text.as_bytes())
    }

    /// The names that the text declares, each one with its place.
    pub(super) fn declared_names(&self) -> impl Iterator<Item = (NameId, u32)> + use<'_, 'a, 'ar> {
        let name = |b: BindingId| self.bindings[b.index()].name;
        self.declared_at
            .iter()
            .map(move |&(start, b)| (name(b), start))
    }

    pub(super) fn name(&mut self, text: &str) -> NameId {
        self.name_ids.find_or_add(&mut self.names, text)
    }

    /// (M3-P4, E9) The kind markers of a class whose body (or heritage) holds a direct eval:
    /// eval code can use the class's private names, and the VM tells it their kinds from the
    /// class scope's slot names (ep9_bytecode `eval_context.rs`). One marker slot per private
    /// method (`#.method-x`, `#.static-method-x`) and per static accessor
    /// (`#.static-accessor-x`); an instance accessor has its setter slot `#.set-x`, and a field
    /// has none. The slots hold nothing. A class without a direct eval gets no marker, so its
    /// code does not change.
    fn private_kind_markers(&mut self, class_scope: ScopeId) {
        let mut markers = Vec::new();
        for &b in &self.scopes[class_scope.index()].bindings {
            let binding = &self.bindings[b.index()];
            let BindingKind::PrivateName { kind, is_static } = binding.kind else {
                continue;
            };
            let name = self.names.get(binding.name);
            if name.starts_with("#.") {
                continue;
            }
            let prefix = match (kind, is_static) {
                (PrivateKind::Method, false) => "#.method-",
                (PrivateKind::Method, true) => "#.static-method-",
                (PrivateKind::Getter | PrivateKind::Setter | PrivateKind::GetterSetter, true) => {
                    "#.static-accessor-"
                }
                _ => continue,
            };
            markers.push((prefix, name[1..].to_owned(), is_static));
        }
        for (prefix, text, is_static) in markers {
            let id = self.names.add(prefix, &text);
            self.declare(
                class_scope,
                id,
                BindingKind::PrivateName {
                    kind: PrivateKind::Method,
                    is_static,
                },
                None,
            );
        }
    }

    /// (CX2-E9-1) `heritage` holds a direct eval (see [`FindDirectEval`]). The walk of an
    /// outer heritage has already walked this one if it is nested: then the kept result
    /// answers, when it can, for this class's budget.
    fn holds_direct_eval(&mut self, heritage: &Expression<'a>) -> bool {
        let budget = self.cap.saturating_sub(self.depth);
        let key = heritage_key(heritage);
        if let Some(found) = self
            .heritage_walks
            .get(&key)
            .and_then(|w| w.holds_direct_eval(budget))
        {
            return found;
        }
        let mut find = FindDirectEval {
            budget,
            nesting: 0,
            peak: 0,
            evals: 0,
            trips: 0,
            walks: &mut self.heritage_walks,
        };
        find.heritage(heritage);
        self.heritage_walks[&key]
            .holds_direct_eval(budget)
            .expect("a walk with this budget answers for it")
    }

    fn private_name(&mut self, text: &'a str) -> NameId {
        if let Some(&id) = self.private_ids.get(text) {
            return id;
        }
        let id = self.names.add("#", text);
        self.private_ids.insert(text, id);
        id
    }

    /// Depth check at a cycle point. Always pair with [`Self::leave`].
    #[inline]
    fn enter(&mut self, span: Span) -> bool {
        self.depth += 1;
        if self.too_deep.is_some() {
            return false;
        }
        // Layer 1 backstop (l1.rs): on a thread smaller than the budget the walk stops here too;
        // the result is RangeError StackLimit (review R2 F1; scope/mod.rs), at the cap TooDeep.
        if self.depth > self.cap || crate::l1::backstop(self.depth) {
            self.too_deep = Some((span.start, self.depth <= self.cap));
            return false;
        }
        true
    }

    #[inline]
    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn new_scope(
        &mut self,
        kind: ScopeKind,
        parent: Option<ScopeId>,
        function: FunctionId,
        span: Span,
        strict: bool,
        oxc: Option<&OxcScope>,
    ) -> ScopeId {
        let id = ScopeId::of(self.scopes.len());
        self.scopes.push(ScopeInfo {
            id,
            kind,
            parent,
            function,
            span: ByteSpan::of(span),
            strict,
            bindings: BindingList::new(),
            context_slots: BindingList::new(),
            needs_context: false,
            sloppy_eval: false,
            parameter_env: false,
            contains_eval: false,
            per_iteration: PerIteration::No,
            hoisted_functions: Vec::new(),
            class: None,
        });
        self.scope_extra.push(ScopeExtra::default());
        if self.ids.is_none() {
            if let Some(node) = oxc {
                node.set(Some(oxc_semantic::ScopeId::from_usize(id.index())));
            }
        } else if let Some(o) = oxc.and_then(Cell::get)
            && let Some(slot) = self.by_oxc_scope.get_mut(o.index())
        {
            *slot = id.0;
        }
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn new_function(
        &mut self,
        id: FunctionId,
        kind: FunctionKind,
        span: Span,
        strict: bool,
        outer_scope: Option<ScopeId>,
        scope: ScopeId,
        name_scope: Option<(ScopeId, BindingId)>,
    ) {
        assert_eq!(
            id.index(),
            self.functions.len(),
            "function ids are preorder"
        );
        self.functions.push(FunctionInfo {
            id,
            kind,
            is_async: false,
            is_generator: false,
            is_static: false,
            parent: (id.0 > 0).then_some(self.cur_fn),
            span: ByteSpan::of(span),
            strict,
            outer_scope,
            scope,
            body_scope: scope,
            name_scope: name_scope.map(|(s, _)| s),
            params: ParamList::EMPTY,
            simple_params: true,
            has_parameter_expressions: false,
            this: None,
            new_target: None,
            arguments: None,
            mapped_arguments: false,
            home_object: None,
            callee: None,
            self_name: name_scope.map(|(_, b)| b),
            calls_eval: false,
            calls_sloppy_eval: false,
            register_count: 0,
        });
        self.fn_extra.push(FunctionExtra {
            param_base: self.param_ends.len(),
            ..FunctionExtra::default()
        });
    }

    /// The binding that `scope` itself declares for `name`.
    #[inline]
    pub(super) fn own(&self, scope: ScopeId, name: NameId) -> Option<BindingId> {
        let list = &self.scopes[scope.index()].bindings;
        if list.len() <= FEW_NAMES {
            let has_name = |b: &BindingId| self.binding_names[b.index()] == name;
            list.iter().copied().find(has_name)
        } else {
            self.declared.get(declared_key(scope, name)).map(BindingId)
        }
    }

    /// The last binding of `scope` is new. [`Self::own`] finds the first one of a name.
    fn index_last_binding(&mut self, scope: ScopeId) {
        let list = &self.scopes[scope.index()].bindings;
        let new = match list.len() {
            0..=FEW_NAMES => return,
            n if n == FEW_NAMES + 1 => 0,
            n => n - 1,
        };
        for b in &list[new..] {
            let key = declared_key(scope, self.binding_names[b.index()]);
            if self.declared.get(key).is_none() {
                self.declared.insert(key, b.0);
            }
        }
    }

    /// Declare `name` in `scope`. Var-like redeclarations share one binding.
    pub(super) fn declare(
        &mut self,
        scope: ScopeId,
        name: NameId,
        kind: BindingKind,
        span: Option<Span>,
    ) -> BindingId {
        self.declare_full(scope, name, kind, span, true)
    }

    pub(super) fn declare_full(
        &mut self,
        scope: ScopeId,
        name: NameId,
        kind: BindingKind,
        span: Option<Span>,
        record_site: bool,
    ) -> BindingId {
        use BindingKind as K;
        if let Some(existing) = self.own(scope, name) {
            let old = self.bindings[existing.index()].kind;
            let merged = match (old, kind) {
                (K::Var | K::Function | K::Parameter | K::Arguments, K::Var)
                | (K::Function | K::Parameter, K::Function)
                | (K::BlockFunction, K::BlockFunction)
                | (K::Parameter, K::Parameter) => Some(old),
                (K::Var, K::Function) => Some(K::Function),
                (K::PrivateName { kind: a, is_static }, K::PrivateName { kind: b, .. }) => {
                    Some(K::PrivateName {
                        kind: match (a, b) {
                            (PrivateKind::Getter, PrivateKind::Setter)
                            | (PrivateKind::Setter, PrivateKind::Getter) => {
                                PrivateKind::GetterSetter
                            }
                            _ => a,
                        },
                        is_static,
                    })
                }
                // The other ones are early errors (`redeclare.rs`).
                _ => None,
            };
            let place = span.map(ByteSpan::of);
            self.declared_again(existing, kind, place, merged.is_some());
            if let Some(merged) = merged {
                self.bindings[existing.index()].kind = merged;
                self.decls[existing.index()] += 1;
                if let (Some(span), true) = (span, record_site) {
                    self.declared_at.push((span.start, existing));
                }
                return existing;
            }
        }
        let id = BindingId::of(self.bindings.len());
        self.bindings.push(Binding {
            name,
            kind,
            scope,
            span: span.map(ByteSpan::of),
            location: BindingLocation::Register(0),
            context_reason: None,
            tdz: kind.has_tdz(),
            init_pos: 0,
            captured: false,
            referenced: false,
            exported: false,
            annex_b_var: None,
            init_from: None,
        });
        self.binding_names.push(name);
        self.decls.push(1);
        self.scopes[scope.index()].bindings.push(id);
        self.index_last_binding(scope);
        if let (Some(span), true) = (span, record_site) {
            self.declared_at.push((span.start, id));
        }
        id
    }

    fn mark_exported(&mut self, binding: BindingId, scope: ScopeId) {
        if self.exporting && self.module && scope.0 == 0 {
            self.bindings[binding.index()].exported = true;
        }
    }

    fn push_reference(&mut self, name: NameId, kind: RefKind, span: Span) -> RefId {
        let id = RefId::of(self.references.len());
        self.references.push(Reference {
            name,
            kind,
            scope: self.cur_scope,
            function: self.cur_fn,
            span: ByteSpan::of(span),
            resolution: Resolution::Global,
        });
        id
    }

    fn implicit_ref(&mut self, span: Span, key: ImplicitRef, name: NameId, kind: RefKind) {
        let r = self.push_reference(name, kind, span);
        self.implicit.push((span.start, key, r));
    }

    /// A `#x` reference (`o.#x`, `#x in o`). Inside a class heritage it records the classes
    /// whose private names it must skip (see `heritage_of`).
    fn private_ref(&mut self, span: Span, name: NameId) {
        let r = self.push_reference(name, RefKind::PrivateName, span);
        self.implicit.push((span.start, ImplicitRef::Private, r));
        if !self.heritage_of.is_empty() {
            let mut copy = Vec::with_capacity_in(self.heritage_of.len(), self.arena);
            copy.extend_from_slice(&self.heritage_of);
            const { assert!(!std::mem::needs_drop::<ScopeId>()) };
            self.private_skips.insert(r, copy.leak());
        }
    }

    fn identifier(&mut self, it: &IdentifierReference<'a>, export: bool) {
        let name = self.name(it.name.as_str());
        let Some(ids) = self.ids else {
            let kind = if export {
                RefKind::Export
            } else {
                RefKind::Identifier {
                    read: true,
                    write: false,
                }
            };
            let r = self.push_reference(name, kind, it.span);
            it.reference_id
                .set(Some(ReferenceId::from_usize(r.index())));
            return;
        };
        let oxc = it.reference_id.get();
        let kind = if export {
            RefKind::Export
        } else {
            let flags = oxc.map(|id| ids.get_reference(id).flags());
            RefKind::Identifier {
                read: flags.is_none_or(|f| f.is_read()),
                write: flags.is_some_and(|f| f.is_write()),
            }
        };
        let r = self.push_reference(name, kind, it.span);
        if let Some(slot) = oxc.and_then(|id| self.by_oxc_reference.get_mut(id.index())) {
            *slot = r.0;
        }
    }

    fn decl_ident(&mut self, id: &BindingIdentifier<'a>, decl: Decl) -> BindingId {
        let name = self.name(id.name.as_str());
        match decl {
            Decl::Var { assign } => {
                let scope = self.var_scope;
                if self.cur_scope != scope {
                    self.nested_var(self.cur_scope, name, ByteSpan::of(id.span));
                }
                let b = self.declare(scope, name, BindingKind::Var, Some(id.span));
                self.mark_exported(b, scope);
                if assign {
                    self.implicit_ref(id.span, ImplicitRef::VarInit, name, RefKind::VarInit);
                }
                b
            }
            Decl::Lexical { kind, init_pos } => {
                let scope = self.cur_scope;
                let b = self.declare(scope, name, kind, Some(id.span));
                self.bindings[b.index()].init_pos = init_pos;
                self.mark_exported(b, scope);
                b
            }
            Decl::Param { end } => {
                let b = self.declare(self.cur_scope, name, BindingKind::Parameter, Some(id.span));
                self.param_ends.push((b, end));
                b
            }
            Decl::Catch => self.declare(
                self.cur_scope,
                name,
                BindingKind::CatchParameter,
                Some(id.span),
            ),
        }
    }

    /// Declare every name in a binding pattern and visit its expressions (defaults, computed
    /// keys) in the current scope.
    fn decl_pattern(&mut self, pattern: &BindingPattern<'a>, decl: Decl) {
        if self.enter(pattern.span()) {
            match pattern {
                BindingPattern::BindingIdentifier(id) => {
                    self.decl_ident(id, decl);
                }
                BindingPattern::ObjectPattern(object) => {
                    for property in &object.properties {
                        if property.key.is_computed() {
                            self.pattern_expressions = true;
                            self.visit_property_key(&property.key);
                        }
                        self.decl_pattern(&property.value, decl);
                    }
                    if let Some(rest) = &object.rest {
                        self.decl_pattern(&rest.argument, decl);
                    }
                }
                BindingPattern::ArrayPattern(array) => {
                    for element in array
                        .elements
                        .iter()
                        .filter_map(ArrayPatternElement::as_binding_pattern)
                    {
                        self.decl_pattern(element, decl);
                    }
                    if let Some(rest) = &array.rest {
                        self.decl_pattern(&rest.argument, decl);
                    }
                }
                BindingPattern::AssignmentPattern(assign) => {
                    self.decl_pattern(&assign.left, decl);
                    self.pattern_expressions = true;
                    self.visit_expression(&assign.right);
                }
            }
        }
        self.leave();
    }

    fn enter_function(&mut self, f: FunctionId, scope: ScopeId, strict: bool) -> Saved {
        let saved = Saved {
            scope: self.cur_scope,
            function: self.cur_fn,
            var_scope: self.var_scope,
            strict: self.strict,
        };
        self.cur_fn = f;
        self.cur_scope = scope;
        self.var_scope = scope;
        self.strict = strict;
        saved
    }

    fn restore(&mut self, saved: Saved) {
        self.cur_scope = saved.scope;
        self.cur_fn = saved.function;
        self.var_scope = saved.var_scope;
        self.strict = saved.strict;
    }

    /// Parameters, then the split body scope if a parameter has an expression.
    fn params(&mut self, params: &FormalParameters<'a>, body_span: Span) {
        let f = self.cur_fn;
        let outer_flag = std::mem::replace(&mut self.pattern_expressions, false);
        let repeats = self.conflicts.parameters.len();
        let mut simple = params.rest.is_none();
        let base = self.open_params.len();
        for item in &params.items {
            let end = item.span.end;
            let binding = match &item.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    Some(self.decl_ident(id, Decl::Param { end }))
                }
                pattern => {
                    simple = false;
                    self.decl_pattern(pattern, Decl::Param { end });
                    None
                }
            };
            if let Some(init) = &item.initializer {
                simple = false;
                self.pattern_expressions = true;
                self.visit_expression(init);
            }
            self.open_params.push(Param {
                span: ByteSpan::of(item.span),
                binding,
                rest: false,
            });
        }
        if let Some(rest) = &params.rest {
            let end = rest.span.end;
            let binding = match &rest.rest.argument {
                BindingPattern::BindingIdentifier(id) => {
                    Some(self.decl_ident(id, Decl::Param { end }))
                }
                pattern => {
                    self.decl_pattern(pattern, Decl::Param { end });
                    None
                }
            };
            self.open_params.push(Param {
                span: ByteSpan::of(rest.span),
                binding,
                rest: true,
            });
        }
        // Sloppy duplicates: only the last parameter of a name binds it. The others stay in the
        // list without a binding: an argument still goes to each of them, but no name reads it
        // (`function f(a, a) { return a; }` gives its second argument).
        //
        // `unbind_repeats` (at the end of this file) walks a short list as it is and asks a set
        // for a long one: `new Function` can get thousands of parameters, and a walk of all later
        // parameters for each one is N * N / 2 steps.
        unbind_repeats(&mut self.open_params[base..]);
        let start = self.params.len() as u32;
        self.params.extend_from_slice(&self.open_params[base..]);
        self.open_params.truncate(base);
        let list = ParamList {
            start,
            end: self.params.len() as u32,
        };
        let sloppy_function =
            !self.strict && self.functions[f.index()].kind == FunctionKind::Normal;
        self.end_parameters(repeats, !simple || !sloppy_function);
        let has_expressions = std::mem::replace(&mut self.pattern_expressions, outer_flag);
        let info = &mut self.functions[f.index()];
        info.params = list;
        info.simple_params = simple;
        info.has_parameter_expressions = has_expressions;
        if has_expressions {
            let (scope, strict) = (info.scope, info.strict);
            let body = self.new_scope(
                ScopeKind::FunctionBody,
                Some(scope),
                f,
                body_span,
                strict,
                None,
            );
            self.functions[f.index()].body_scope = body;
            self.cur_scope = body;
            self.var_scope = body;
        }
    }

    fn function(&mut self, it: &Function<'a>, kind: FunctionKind, is_static: bool) {
        let fid = FunctionId::of(self.functions.len());
        let outer = self.cur_scope;
        if it.r#type == FunctionType::FunctionDeclaration {
            let name = match &it.id {
                Some(id) => self.name(id.name.as_str()),
                None => self.n_default,
            };
            let at_top = self.cur_scope == self.var_scope;
            let (scope, kind) = if at_top {
                (self.var_scope, BindingKind::Function)
            } else {
                (self.cur_scope, BindingKind::BlockFunction)
            };
            let b = self.declare(scope, name, kind, it.id.as_ref().map(|id| id.span));
            self.mark_exported(b, scope);
            if kind == BindingKind::BlockFunction {
                let plain = !it.r#async && !it.generator;
                if self.decls[b.index()] == 1 {
                    if plain && !self.strict {
                        self.fn_extra[self.cur_fn.index()].block_functions.push(b);
                    }
                } else if let Some(id) = &it.id {
                    self.block_function_again(b, ByteSpan::of(id.span), plain);
                }
            }
            self.scopes[scope.index()].hoisted_functions.push((b, fid));
        }
        let strict = self.strict
            || it
                .body
                .as_ref()
                .is_some_and(|b| b.has_use_strict_directive());
        // The `Function` constructor's function binds no name (function_ctor.rs F7).
        let own_name =
            fid.0 != 1 || !(self.one_is_declared || crate::function_ctor::is_dynamic_function());
        let name_scope = match (&it.id, it.r#type) {
            (Some(id), FunctionType::FunctionExpression) if own_name => {
                let s = self.new_scope(
                    ScopeKind::FunctionName,
                    Some(outer),
                    fid,
                    it.span,
                    strict,
                    None,
                );
                let name = self.name(id.name.as_str());
                let b = self.declare(s, name, BindingKind::FunctionName, Some(id.span));
                Some((s, b))
            }
            _ => None,
        };
        let parent = name_scope.map_or(outer, |(s, _)| s);
        let scope = self.new_scope(
            ScopeKind::Function,
            Some(parent),
            fid,
            it.span,
            strict,
            Some(&it.scope_id),
        );
        self.new_function(fid, kind, it.span, strict, Some(outer), scope, name_scope);
        let info = &mut self.functions[fid.index()];
        info.is_async = it.r#async;
        info.is_generator = it.generator;
        info.is_static = is_static;
        if it.r#type == FunctionType::FunctionDeclaration {
            self.fn_extra[fid.index()].made = Made::AtScopeEntry;
        }
        self.function_at.push((it.span.start, fid));

        let saved = self.enter_function(fid, scope, strict);
        let body_span = it.body.as_ref().map_or(it.span, |b| b.span);
        self.params(&it.params, body_span);
        if let Some(body) = &it.body {
            self.visit_statements(&body.statements);
            if let Some(skipped) = self.skipped {
                self.skipped_body(skipped, body.span);
            }
        }
        self.finish_function(fid);
        self.restore(saved);
    }

    /// The references of a blank body to what is around it, in the scope of the body (H04, a
    /// skeleton unit). Each one is there once, as a read: only that the name is used from this
    /// function counts for a binding outside it (register or context slot, hole checks), and
    /// only the use of the home object for the code that makes the closure.
    fn skipped_body(&mut self, skipped: &'a Skipped<'a>, body: Span) {
        let Some(facts) = skipped.take(body.start) else {
            return;
        };
        let at = Span::new(body.start, body.start + 1);
        let read = RefKind::Identifier {
            read: true,
            write: false,
        };
        for name in skipped.free(facts) {
            let name = self.name(name);
            self.push_reference(name, read, at);
        }
        if facts.uses & recognize::HOME_OBJECT != 0 {
            self.push_reference(self.n_home_object, RefKind::HomeObject, at);
        }
    }

    /// A synthetic class function (default constructor, member initializers).
    fn synthetic(
        &mut self,
        kind: FunctionKind,
        class_scope: ScopeId,
        span: Span,
        is_static: bool,
    ) -> FunctionId {
        let fid = FunctionId::of(self.functions.len());
        let scope = self.new_scope(
            ScopeKind::Function,
            Some(class_scope),
            fid,
            span,
            true,
            None,
        );
        self.new_function(fid, kind, span, true, Some(class_scope), scope, None);
        self.functions[fid.index()].is_static = is_static;
        self.fn_extra[fid.index()].made = Made::ByClass;
        fid
    }

    /// Run `visit` with a synthetic function as the current function.
    fn in_synthetic(&mut self, f: Option<FunctionId>, visit: impl FnOnce(&mut Self)) {
        let f = f.expect("the class needs this synthetic function");
        let scope = self.functions[f.index()].scope;
        let saved = self.enter_function(f, scope, true);
        visit(self);
        self.restore(saved);
    }

    fn for_in_of(
        &mut self,
        span: Span,
        oxc: Option<&OxcScope>,
        left: &ForStatementLeft<'a>,
        right: &Expression<'a>,
        body: &Statement<'a>,
    ) {
        let outer = self.cur_scope;
        let scope = self.new_scope(
            ScopeKind::For,
            Some(outer),
            self.cur_fn,
            span,
            self.strict,
            oxc,
        );
        self.cur_scope = scope;
        match left {
            ForStatementLeft::VariableDeclaration(decl) => {
                let lexical = lexical_kind(decl.kind);
                if lexical.is_some() {
                    self.scopes[scope.index()].per_iteration = PerIteration::Fresh;
                }
                for declarator in &decl.declarations {
                    let d = match lexical {
                        None => Decl::Var { assign: true },
                        Some(kind) => Decl::Lexical {
                            kind,
                            init_pos: right.span().end,
                        },
                    };
                    self.decl_pattern(&declarator.id, d);
                    if let Some(init) = &declarator.init {
                        self.visit_expression(init);
                    }
                }
            }
            target => self.visit_assignment_target(target.to_assignment_target()),
        }
        self.visit_expression(right);
        self.visit_statement(body);
        self.cur_scope = outer;
    }

    /// `if (x) function f() {}` (Annex B.3.3): the function is in a synthetic block.
    fn if_branch(&mut self, statement: &Statement<'a>) {
        if let Statement::FunctionDeclaration(f) = statement {
            let outer = self.cur_scope;
            let block = self.new_scope(
                ScopeKind::Block,
                Some(outer),
                self.cur_fn,
                f.span,
                self.strict,
                None,
            );
            self.synthetic_blocks.push((f.span.start, block));
            self.cur_scope = block;
            self.visit_statement(statement);
            self.cur_scope = outer;
        } else {
            self.visit_statement(statement);
        }
    }
}

fn lexical_kind(kind: VariableDeclarationKind) -> Option<BindingKind> {
    match kind {
        VariableDeclarationKind::Var => None,
        VariableDeclarationKind::Let => Some(BindingKind::Let),
        VariableDeclarationKind::Const => Some(BindingKind::Const),
        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing => {
            Some(BindingKind::Using)
        }
    }
}

/// (M3-P4, CX2-E9-1) The marker binding of a class's heritage scope
/// (`ClassInfo::heritage_scope`). The VM knows the name (ep9_bytecode `eval_context.rs`); it
/// starts with `#.`, so no source text can spell it.
pub(crate) const HERITAGE_MARKER: &str = "#.heritage";

/// (CX2-E9-1) Finds a direct eval in a class heritage, also in the functions and classes
/// inside it. Past `budget` nested nodes it answers yes: a heritage scope too many does no
/// harm, and the main walk reports the depth.
///
/// The answer for a heritage with budget `b` is: it holds a direct eval, or its nesting
/// height (nodes counted by `enter`) is more than `b` (then any walk with budget `b` trips).
/// One walk keeps that for every heritage it passes ([`HeritageWalk`]), so a heritage nested
/// in n others is walked once, not n times: n nested heritages cost O(n) nodes, not
/// O(n^2). The walk does not stop at the first eval, so every kept result is whole.
struct FindDirectEval<'w, 'ar> {
    budget: u32,
    /// Nodes entered and not yet left, and the most at once since the last reset.
    nesting: u32,
    peak: u32,
    /// Direct evals found and budget trips, in all.
    evals: u64,
    trips: u64,
    walks: &'w mut AMap<'ar, (u32, u32), HeritageWalk, RandomState>,
}

/// What one [`FindDirectEval`] walk found in one heritage expression.
#[derive(Clone, Copy)]
struct HeritageWalk {
    /// The walk found a direct eval.
    eval: bool,
    /// The budget the walk had at the heritage.
    budget: u32,
    /// No trip: `height` is the heritage's nesting height (at most `budget`). A trip: the
    /// height is more than `budget`.
    whole: bool,
    height: u32,
}

impl HeritageWalk {
    /// The answer of a walk of this heritage with budget `b`, if this walk tells it.
    fn holds_direct_eval(&self, b: u32) -> Option<bool> {
        if self.eval {
            Some(true)
        } else if self.whole {
            Some(self.height > b)
        } else {
            // height > self.budget: a walk with a budget no larger trips too.
            (b <= self.budget).then_some(true)
        }
    }
}

/// The key of a heritage expression in [`Builder::heritage_walks`]: its span. Two heritage
/// expressions never have the same span (a nested one starts after its `class`).
fn heritage_key(e: &Expression<'_>) -> (u32, u32) {
    let s = e.span();
    (s.start, s.end)
}

#[cfg(test)]
thread_local! {
    /// Tests: nodes that [`FindDirectEval`] entered.
    pub(super) static HERITAGE_NODES: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
}

impl FindDirectEval<'_, '_> {
    fn enter(&mut self) -> bool {
        #[cfg(test)]
        HERITAGE_NODES.with(|n| n.set(n.get() + 1));
        if self.budget == 0 {
            self.trips += 1;
            return false;
        }
        self.budget -= 1;
        self.nesting += 1;
        self.peak = self.peak.max(self.nesting);
        true
    }

    fn leave(&mut self) {
        self.budget += 1;
        self.nesting -= 1;
    }

    /// Walks the heritage expression `e` and keeps what it found.
    fn heritage(&mut self, e: &Expression<'_>) {
        let (evals, trips, peak, nesting, budget) =
            (self.evals, self.trips, self.peak, self.nesting, self.budget);
        self.peak = nesting;
        self.visit_expression(e);
        let walk = HeritageWalk {
            eval: self.evals > evals,
            budget,
            whole: self.trips == trips,
            height: self.peak - nesting,
        };
        self.peak = self.peak.max(peak);
        self.walks.insert(heritage_key(e), walk);
    }
}

impl<'a> Visit<'a> for FindDirectEval<'_, '_> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.enter() {
            walk::walk_expression(self, it);
            self.leave();
        }
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.enter() {
            walk::walk_statement(self, it);
            self.leave();
        }
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if self.enter() {
            walk::walk_assignment_target(self, it);
            self.leave();
        }
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        if self.enter() {
            walk::walk_binding_pattern(self, it);
            self.leave();
        }
    }

    fn visit_class_heritage(&mut self, it: &ClassHeritage<'a>) {
        // As `walk_class_heritage`, keeping what the expression holds.
        self.heritage(&it.expression);
        if let Some(type_arguments) = &it.type_arguments {
            self.visit_ts_type_parameter_instantiation(type_arguments);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if is_direct_eval(it) {
            self.evals += 1;
        }
        walk::walk_call_expression(self, it);
    }
}

/// A direct eval: `eval(...)` or `(eval)(...)`, not `eval?.(...)` (ECMA-262 EvaluateCall).
fn is_direct_eval(call: &CallExpression<'_>) -> bool {
    if call.optional {
        return false;
    }
    let mut callee = &call.callee;
    while let Expression::ParenthesizedExpression(p) = callee {
        callee = &p.expression;
    }
    matches!(callee, Expression::Identifier(id) if id.name == "eval")
}

impl<'a> Visit<'a> for Builder<'a, '_> {
    // Cycle points: depth check (layer 3).

    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.enter(it.span()) {
            walk::walk_expression(self, it);
        }
        self.leave();
    }

    fn visit_statement(&mut self, it: &Statement<'a>) {
        if self.enter(it.span()) {
            walk::walk_statement(self, it);
        }
        self.leave();
    }

    fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
        if self.enter(it.span()) {
            walk::walk_assignment_target(self, it);
        }
        self.leave();
    }

    fn visit_binding_pattern(&mut self, it: &BindingPattern<'a>) {
        // Every binding pattern is declared through `decl_pattern`; this path only keeps a
        // future AST change from recursing unchecked.
        if self.enter(it.span()) {
            walk::walk_binding_pattern(self, it);
        }
        self.leave();
    }

    // Scopes.

    fn visit_program(&mut self, it: &Program<'a>) {
        let strict = self.module || it.has_use_strict_directive();
        let kind = if self.module {
            ScopeKind::Module
        } else {
            ScopeKind::Script
        };
        let root = self.new_scope(
            kind,
            None,
            FunctionId(0),
            it.span,
            strict,
            Some(&it.scope_id),
        );
        if it.body.len() > 64 {
            let root_bindings = it.body.len().min(self.bindings.capacity()).min(65_536);
            let root_hoisted = it.body.len().min(self.functions.capacity()).min(65_536);
            let root_info = &mut self.scopes[root.index()];
            root_info.bindings.try_reserve(root_bindings);
            let _ = root_info.hoisted_functions.try_reserve(root_hoisted);
            self.declared.try_reserve(root_bindings.min(32_768));
        }
        let fkind = if self.module {
            FunctionKind::Module
        } else {
            FunctionKind::Script
        };
        self.new_function(FunctionId(0), fkind, it.span, strict, None, root, None);
        self.cur_fn = FunctionId(0);
        self.cur_scope = root;
        self.var_scope = root;
        self.strict = strict;
        self.visit_statements(&it.body);
        self.finish_function(FunctionId(0));
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        let outer = self.cur_scope;
        self.cur_scope = self.new_scope(
            ScopeKind::Block,
            Some(outer),
            self.cur_fn,
            it.span,
            self.strict,
            Some(&it.scope_id),
        );
        self.visit_statements(&it.body);
        self.cur_scope = outer;
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.if_branch(&it.consequent);
        if let Some(alternate) = &it.alternate {
            self.if_branch(alternate);
        }
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        let outer = self.cur_scope;
        let scope = self.new_scope(
            ScopeKind::For,
            Some(outer),
            self.cur_fn,
            it.span,
            self.strict,
            Some(&it.scope_id),
        );
        self.cur_scope = scope;
        if let Some(init) = &it.init {
            match init {
                ForStatementInit::VariableDeclaration(decl) => {
                    if decl.kind == VariableDeclarationKind::Let {
                        self.scopes[scope.index()].per_iteration = PerIteration::Copy;
                    }
                    self.visit_variable_declaration(decl);
                }
                expr => self.visit_expression(expr.to_expression()),
            }
        }
        if let Some(test) = &it.test {
            self.visit_expression(test);
        }
        if let Some(update) = &it.update {
            self.visit_expression(update);
        }
        self.visit_statement(&it.body);
        self.cur_scope = outer;
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.for_in_of(it.span, Some(&it.scope_id), &it.left, &it.right, &it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.for_in_of(it.span, Some(&it.scope_id), &it.left, &it.right, &it.body);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.visit_expression(&it.discriminant);
        let outer = self.cur_scope;
        self.cur_scope = self.new_scope(
            ScopeKind::Switch,
            Some(outer),
            self.cur_fn,
            it.span,
            self.strict,
            Some(&it.scope_id),
        );
        for case in &it.cases {
            if let Some(test) = &case.test {
                self.visit_expression(test);
            }
            self.visit_statements(&case.consequent);
        }
        self.cur_scope = outer;
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.visit_expression(&it.object);
        let outer = self.cur_scope;
        self.cur_scope = self.new_scope(
            ScopeKind::With,
            Some(outer),
            self.cur_fn,
            it.span,
            self.strict,
            Some(&it.scope_id),
        );
        self.visit_statement(&it.body);
        self.cur_scope = outer;
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        let outer = self.cur_scope;
        let scope = self.new_scope(
            ScopeKind::Catch,
            Some(outer),
            self.cur_fn,
            it.span,
            self.strict,
            Some(&it.scope_id),
        );
        self.cur_scope = scope;
        if let Some(param) = &it.param {
            let pattern = !matches!(param.pattern, BindingPattern::BindingIdentifier(_));
            self.scope_extra[scope.index()].catch_pattern = pattern;
            self.decl_pattern(&param.pattern, Decl::Catch);
            // A pattern initializes its names one by one, so a default value or a computed key
            // can read one before its initialization (ECMA-262 CatchClauseEvaluation: the
            // bindings are created uninitialized). Same rule as a non-simple parameter list.
            if pattern {
                let end = param.pattern.span().end;
                for &b in &self.scopes[scope.index()].bindings {
                    let binding = &mut self.bindings[b.index()];
                    binding.tdz = true;
                    binding.init_pos = end;
                }
            }
        }
        let block = ScopeId::of(self.scopes.len());
        self.visit_block_statement(&it.body);
        self.end_catch(scope, block);
        self.cur_scope = outer;
    }

    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        self.function(it, FunctionKind::Normal, false);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let fid = FunctionId::of(self.functions.len());
        let outer = self.cur_scope;
        let strict = self.strict || it.has_use_strict_directive();
        let scope = self.new_scope(
            ScopeKind::Function,
            Some(outer),
            fid,
            it.span,
            strict,
            Some(&it.scope_id),
        );
        self.new_function(
            fid,
            FunctionKind::Arrow,
            it.span,
            strict,
            Some(outer),
            scope,
            None,
        );
        self.functions[fid.index()].is_async = it.r#async;
        self.function_at.push((it.span.start, fid));
        let saved = self.enter_function(fid, scope, strict);
        let body_span = it.get_function_body().map_or(it.span, |b| b.span);
        self.params(&it.params, body_span);
        if let Some(body) = it.get_function_body() {
            self.visit_statements(&body.statements);
        } else if let Some(expr) = it.get_expression() {
            self.visit_expression(expr);
        }
        self.finish_function(fid);
        self.restore(saved);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let outer = self.cur_scope;
        self.visit_decorators(&it.decorators);
        if it.r#type == ClassType::ClassDeclaration {
            let name = match &it.id {
                Some(id) => self.name(id.name.as_str()),
                None => self.n_default,
            };
            let b = self.declare(
                outer,
                name,
                BindingKind::Class,
                it.id.as_ref().map(|id| id.span),
            );
            self.bindings[b.index()].init_pos = it.span.end;
            self.mark_exported(b, outer);
        }
        let class_scope = self.new_scope(
            ScopeKind::Class,
            Some(outer),
            self.cur_fn,
            it.span,
            true,
            Some(&it.scope_id),
        );
        let declaration = it.r#type == ClassType::ClassDeclaration;
        let inner_name = it.id.as_ref().map(|id| {
            let name = self.name(id.name.as_str());
            // A class declaration's identifier maps to the outer binding in `declared_at`.
            let b = self.declare_full(
                class_scope,
                name,
                BindingKind::ClassInner,
                Some(id.span),
                !declaration,
            );
            self.bindings[b.index()].init_pos = it.span.end;
            b
        });
        let saved_strict = self.strict;
        self.cur_scope = class_scope;
        self.strict = true;
        let eval_sites_before = self.eval_sites.len();
        let mut heritage_scope = None;
        if let Some(heritage) = &it.heritage {
            // The heritage stays in the class scope (the inner name is in its TDZ there, and
            // the class context is on the runtime chain), but its private names are the outer
            // ones.
            self.heritage_of.push(class_scope);
            // (CX2-E9-1) A heritage that holds a direct eval gets a scope of its own with a
            // marker binding in its context, so the VM can tell eval code there from eval code
            // in a computed key (see `ClassInfo::heritage_scope`).
            if self.holds_direct_eval(&heritage.expression) {
                let h = self.new_scope(
                    ScopeKind::Block,
                    Some(class_scope),
                    self.cur_fn,
                    heritage.expression.span(),
                    true,
                    None,
                );
                let marker = self.private_name(&HERITAGE_MARKER[1..]);
                self.declare(
                    h,
                    marker,
                    BindingKind::PrivateName {
                        kind: PrivateKind::Method,
                        is_static: false,
                    },
                    None,
                );
                heritage_scope = Some(h);
                self.cur_scope = h;
            }
            self.visit_expression(&heritage.expression);
            self.cur_scope = class_scope;
            self.heritage_of.pop();
        }

        // Private names are visible in the whole class body: declare them first.
        let elements = &it.body.body;
        for element in elements {
            let (key, kind, is_static) = match element {
                ClassElement::MethodDefinition(m) => {
                    let kind = match m.kind {
                        MethodDefinitionKind::Get => PrivateKind::Getter,
                        MethodDefinitionKind::Set => PrivateKind::Setter,
                        _ => PrivateKind::Method,
                    };
                    (&m.key, kind, m.r#static)
                }
                ClassElement::PropertyDefinition(p) => (&p.key, PrivateKind::Field, p.r#static),
                ClassElement::AccessorProperty(p) => (&p.key, PrivateKind::Accessor, p.r#static),
                _ => continue,
            };
            if let PropertyKey::PrivateIdentifier(id) = key {
                let name = self.private_name(id.name.as_str());
                self.declare(
                    class_scope,
                    name,
                    BindingKind::PrivateName { kind, is_static },
                    Some(id.span),
                );
            }
        }

        // Synthetic class-context bindings (P2-CLS-CG, D2). Their names start with `#.`, which
        // no source can spell, so codegen finds them by name in the class scope, and eval code
        // cannot name them (its generated code reads the first three by name: E9). Like every
        // private name they live in the class context.
        //   #.brand          instance brand (any instance private method or accessor)
        //   #.static-brand   static brand (any static private method or accessor)
        //   #.set-x          the setter of private accessor `#x` (`#x` holds the getter)
        //   #.class-field-N  the key of the N-th computed field, after ToPropertyKey
        //   #.method-x, #.static-method-x, #.static-accessor-x
        //                    kind markers, only with a direct eval in the class
        //                    (`private_kind_markers`, after the body)
        let private_method = |e: &ClassElement<'a>, want_static: bool| {
            matches!(e, ClassElement::MethodDefinition(m)
                if m.r#static == want_static && matches!(m.key, PropertyKey::PrivateIdentifier(_)))
        };
        let brands = [(".brand", false), (".static-brand", true)];
        for (text, is_static) in brands {
            if elements.iter().any(|e| private_method(e, is_static)) {
                let name = self.private_name(text);
                self.declare(
                    class_scope,
                    name,
                    BindingKind::PrivateName {
                        kind: PrivateKind::Method,
                        is_static,
                    },
                    None,
                );
            }
        }
        let accessors: Vec<(NameId, bool)> = self.scopes[class_scope.index()]
            .bindings
            .iter()
            .filter_map(|b| match self.bindings[b.index()].kind {
                BindingKind::PrivateName {
                    kind: PrivateKind::Getter | PrivateKind::Setter | PrivateKind::GetterSetter,
                    is_static,
                } => Some((self.bindings[b.index()].name, is_static)),
                _ => None,
            })
            .collect();
        for (accessor, is_static) in accessors {
            let text = self.names.get(accessor)[1..].to_owned();
            let name = self.names.add("#.set-", &text);
            self.declare(
                class_scope,
                name,
                BindingKind::PrivateName {
                    kind: PrivateKind::Method,
                    is_static,
                },
                None,
            );
        }
        let computed_fields = elements
            .iter()
            .filter_map(|e| match e {
                ClassElement::PropertyDefinition(p) if p.key.is_computed() => Some(p.r#static),
                _ => None,
            })
            .enumerate()
            .collect::<Vec<_>>();
        for (n, is_static) in computed_fields {
            let name = self.names.add("#.class-field-", &n.to_string());
            self.declare(
                class_scope,
                name,
                BindingKind::PrivateName {
                    kind: PrivateKind::Field,
                    is_static,
                },
                None,
            );
        }

        // Synthetic functions. Function ids must be a preorder of the parent links (the
        // bytecode verifier's Tree rule), so each initializer is followed at once by the
        // functions inside it: default constructor; instance initializer, then the instance
        // field values; static initializer, then the static field values and static blocks;
        // then the methods and computed keys in source order.
        let derived = it.heritage.is_some();
        let has_constructor = elements.iter().any(|e| {
            matches!(e, ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor)
        });
        let needs_instance = elements.iter().any(|e| match e {
            ClassElement::PropertyDefinition(p) => !p.r#static,
            ClassElement::AccessorProperty(p) => !p.r#static,
            ClassElement::MethodDefinition(m) => {
                !m.r#static && matches!(m.key, PropertyKey::PrivateIdentifier(_))
            }
            _ => false,
        });
        let needs_static = elements.iter().any(|e| match e {
            ClassElement::PropertyDefinition(p) => p.r#static,
            ClassElement::AccessorProperty(p) => p.r#static,
            ClassElement::StaticBlock(_) => true,
            _ => false,
        });
        // One more hidden name, `#.late-fields`: the instance initializer of a class with the mark
        // `abstract` of the TypeScript lowering (`ts/class.rs` C5). No JavaScript class has it.
        let late_fields = it.r#abstract.then(|| {
            let name = self.private_name(LATE_FIELDS);
            self.declare(
                class_scope,
                name,
                BindingKind::PrivateName {
                    kind: PrivateKind::Method,
                    is_static: false,
                },
                None,
            )
        });
        let body_span = it.body.span;
        let default_constructor = (!has_constructor).then(|| {
            let kind = if derived {
                FunctionKind::DefaultDerivedConstructor
            } else {
                FunctionKind::DefaultConstructor
            };
            self.synthetic(kind, class_scope, body_span, false)
        });
        let mut initializers = [None, None];
        for (is_static, needed) in [(false, needs_instance), (true, needs_static)] {
            if !needed {
                continue;
            }
            let kind = if is_static {
                FunctionKind::StaticMembersInitializer
            } else {
                FunctionKind::InstanceMembersInitializer
            };
            let f = Some(self.synthetic(kind, class_scope, body_span, is_static));
            initializers[usize::from(is_static)] = f;
            for element in elements {
                let value = match element {
                    ClassElement::PropertyDefinition(p) if p.r#static == is_static => &p.value,
                    ClassElement::AccessorProperty(p) if p.r#static == is_static => &p.value,
                    ClassElement::StaticBlock(block) if is_static => {
                        self.in_synthetic(f, |s| {
                            let parent = s.cur_scope;
                            let scope = s.new_scope(
                                ScopeKind::StaticBlock,
                                Some(parent),
                                s.cur_fn,
                                block.span,
                                true,
                                Some(&block.scope_id),
                            );
                            s.cur_scope = scope;
                            s.var_scope = scope;
                            s.visit_statements(&block.body);
                        });
                        continue;
                    }
                    _ => continue,
                };
                if let Some(value) = value {
                    self.in_synthetic(f, |s| s.visit_expression(value));
                }
            }
        }
        let [instance, statics] = initializers;

        let mut constructor = default_constructor;
        for element in elements {
            match element {
                ClassElement::MethodDefinition(m) => {
                    self.visit_decorators(&m.decorators);
                    if m.key.is_computed() {
                        self.visit_property_key(&m.key);
                    }
                    let kind = match m.kind {
                        MethodDefinitionKind::Constructor if derived => {
                            FunctionKind::DerivedConstructor
                        }
                        MethodDefinitionKind::Constructor => FunctionKind::ClassConstructor,
                        MethodDefinitionKind::Method => FunctionKind::Method,
                        MethodDefinitionKind::Get => FunctionKind::Getter,
                        MethodDefinitionKind::Set => FunctionKind::Setter,
                    };
                    let method = FunctionId::of(self.functions.len());
                    if m.kind == MethodDefinitionKind::Constructor {
                        constructor = Some(method);
                    }
                    self.function(&m.value, kind, m.r#static);
                    self.fn_extra[method.index()].made = Made::ByClass;
                }
                ClassElement::PropertyDefinition(p) => {
                    self.visit_decorators(&p.decorators);
                    if p.key.is_computed() {
                        self.visit_property_key(&p.key);
                    }
                }
                ClassElement::AccessorProperty(p) => {
                    self.visit_decorators(&p.decorators);
                    if p.key.is_computed() {
                        self.visit_property_key(&p.key);
                    }
                }
                ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
            }
        }
        for f in [default_constructor, instance, statics]
            .into_iter()
            .flatten()
        {
            self.finish_function(f);
        }
        if self.eval_sites.len() > eval_sites_before {
            self.private_kind_markers(class_scope);
        }
        self.scopes[class_scope.index()].class = Some(ClassInfo {
            derived,
            inner_name,
            constructor,
            default_constructor,
            instance_initializer: instance,
            static_initializer: statics,
            late_fields,
            heritage_scope,
        });
        self.cur_scope = outer;
        self.strict = saved_strict;
    }

    fn visit_object_method_property(&mut self, it: &ObjectMethodProperty<'a>) {
        let kind = match it.kind {
            ObjectMethodKind::Method => FunctionKind::Method,
            ObjectMethodKind::Get => FunctionKind::Getter,
            ObjectMethodKind::Set => FunctionKind::Setter,
        };
        if it.key.is_computed() {
            self.visit_property_key(&it.key);
        }
        self.function(&it.value, kind, false);
    }

    // Declarations.

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        let lexical = lexical_kind(it.kind);
        for declarator in &it.declarations {
            let decl = match lexical {
                None => Decl::Var {
                    assign: declarator.init.is_some(),
                },
                Some(kind) => Decl::Lexical {
                    kind,
                    init_pos: declarator.span.end,
                },
            };
            self.decl_pattern(&declarator.id, decl);
            if let Some(init) = &declarator.init {
                self.visit_expression(init);
            }
        }
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        let Some(specifiers) = &it.specifiers else {
            return;
        };
        for specifier in specifiers {
            let (local, namespace) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(s) => (&s.local, false),
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => (&s.local, false),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => (&s.local, true),
            };
            let name = self.name(local.name.as_str());
            let b = self.declare(self.cur_scope, name, BindingKind::Import, Some(local.span));
            // A namespace object is initialized when the module environment is made.
            self.bindings[b.index()].tdz = !namespace;
        }
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        self.exporting = true;
        self.visit_declaration(&it.declaration);
        self.exporting = false;
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        for specifier in &it.specifiers {
            if let ModuleExportName::IdentifierReference(local) = &specifier.local {
                self.identifier(local, true);
            }
        }
    }

    fn visit_export_from_declaration(&mut self, _it: &ExportFromDeclaration<'a>) {}

    fn visit_export_all_declaration(&mut self, _it: &ExportAllDeclaration<'a>) {}

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        self.exporting = true;
        match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                self.function(f, FunctionKind::Normal, false);
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => self.visit_class(c),
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
            other => {
                if let Some(expr) = other.as_expression() {
                    let scope = self.cur_scope;
                    let b = self.declare(scope, self.n_default, BindingKind::Let, None);
                    self.bindings[b.index()].init_pos = it.span.end;
                    self.mark_exported(b, scope);
                    self.visit_expression(expr);
                }
            }
        }
        self.exporting = false;
    }

    // References.

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.identifier(it, false);
    }

    fn visit_this_expression(&mut self, it: &ThisExpression) {
        self.implicit_ref(it.span, ImplicitRef::This, self.n_this, RefKind::This);
    }

    fn visit_new_target(&mut self, it: &NewTarget) {
        self.implicit_ref(
            it.span,
            ImplicitRef::NewTarget,
            self.n_new_target,
            RefKind::NewTarget,
        );
    }

    /// `super.x` and `super[x]`: `super()` is handled in `visit_call_expression`.
    fn visit_super(&mut self, it: &Super) {
        self.implicit_ref(
            it.span,
            ImplicitRef::HomeObject,
            self.n_home_object,
            RefKind::HomeObject,
        );
        self.implicit_ref(it.span, ImplicitRef::This, self.n_this, RefKind::This);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Super(s) = &it.callee {
            self.implicit_ref(s.span, ImplicitRef::Callee, self.n_callee, RefKind::Callee);
            self.implicit_ref(
                s.span,
                ImplicitRef::NewTarget,
                self.n_new_target,
                RefKind::NewTarget,
            );
            self.implicit_ref(s.span, ImplicitRef::This, self.n_this, RefKind::This);
            self.visit_arguments(&it.arguments);
            return;
        }
        if is_direct_eval(it) {
            self.eval_sites.push(EvalSite {
                scope: self.cur_scope,
                function: self.cur_fn,
                var_scope: self.var_scope,
                strict: self.strict,
            });
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.visit_expression(&it.object);
        let name = self.private_name(it.field.name.as_str());
        self.private_ref(it.field.span, name);
    }

    /// The markers of late fields (`ts/class.rs` C5) read a slot of the class. (The third marker is a
    /// read of an enum.)
    fn visit_ts_instantiation_expression(&mut self, it: &TSInstantiationExpression<'a>) {
        self.visit_expression(&it.expression);
        if let Expression::ThisExpression(_) | Expression::UnaryExpression(_) = &it.expression {
            let name = self.private_name(LATE_FIELDS);
            self.private_ref(it.span, name);
        }
    }

    fn visit_private_in_expression(&mut self, it: &PrivateInExpression<'a>) {
        let name = self.private_name(it.left.name.as_str());
        self.private_ref(it.left.span, name);
        self.visit_expression(&it.right);
    }
}

/// The slot of the instance initializer of a class with late fields, without the `#`
/// (`ClassInfo::late_fields`).
const LATE_FIELDS: &str = ".late-fields";

/// Clears the binding of each parameter whose name a later parameter binds again.
fn unbind_repeats(list: &mut [Param]) {
    /// Up to this many parameters the walk of the later ones is cheaper than a set.
    const FEW: usize = 32;
    if list.len() <= FEW {
        for i in 0..list.len() {
            if let Some(b) = list[i].binding
                && list[i + 1..].iter().any(|p| p.binding == Some(b))
            {
                list[i].binding = None;
            }
        }
        return;
    }
    // From the last one to the first: a binding that is in the set belongs to a later one.
    let mut later: HashSet<BindingId> = HashSet::with_capacity(list.len());
    for p in list.iter_mut().rev() {
        if let Some(b) = p.binding
            && !later.insert(b)
        {
            p.binding = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loop of before: for each parameter a walk of all later ones.
    fn old(list: &mut [Param]) {
        for i in 0..list.len() {
            if let Some(b) = list[i].binding
                && list[i + 1..].iter().any(|p| p.binding == Some(b))
            {
                list[i].binding = None;
            }
        }
    }

    /// [`unbind_repeats`] gives what the loop of before gives, on both sides of its limit:
    /// lists of 0 to 80 parameters with patterns (no binding), a rest parameter and repeats.
    #[test]
    fn params_last_of_a_name() {
        // A fixed sequence (xorshift), so a failure comes again.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut repeats = 0;
        for len in 0..=80_usize {
            for round in 0..50 {
                // From "nearly all equal" to "nearly all different".
                let names = [1, 2, 5, 16, 40, 1000][round % 6];
                let list: Vec<Param> = (0..len)
                    .map(|i| Param {
                        span: ByteSpan {
                            start: i as u32,
                            end: i as u32 + 1,
                        },
                        binding: (next(8) != 0).then(|| BindingId::of(next(names))),
                        rest: i + 1 == len && round % 2 == 0,
                    })
                    .collect();
                let (mut a, mut b) = (list.clone(), list.clone());
                unbind_repeats(&mut a);
                old(&mut b);
                assert_eq!(a, b, "{list:?}");
                repeats += usize::from(a != list);
            }
        }
        assert!(repeats > 500, "{repeats} lists with a repeat");
    }
}
