//! Which declarations of one name may stand together (ECMA-262, the early errors on
//! LexicallyDeclaredNames, VarDeclaredNames and BoundNames, and Annex B.3). The walk of
//! `collect.rs` finds each pair that may not: a [`Conflict`].
//!
//! ```text
//! a second declaration in one scope ---- declare_full, block_function_again --+
//! a `var` that leaves a block ---------- end_nested_vars, after the walk -------+--> conflicts
//! `let` against a parameter ------------ finish_function, for a split body ----+
//! a name against a `catch` parameter --- visit_catch_clause -------------------+
//! ```
//!
//! | Where | Two declarations of one name are an error | Rule |
//! |---|---|---|
//! | one scope | when one of them is lexical: `let`, `const`, `using`, `class`, an import, a function in a block, a function at the top of a module | 14.2.1, 14.12.1, 15.2.1, 16.1.1, 16.2.1.1 |
//! | a block | but not for two plain functions in sloppy code. An async or a generator function is not plain | B.3.2.4, B.3.2.5 |
//! | a `var` in a block | when a scope between the `var` and the scope that gets it declares the name lexically. The `var` can come first | 14.2.1, 14.7.4.1, 14.7.5.1 |
//! | a `catch` | its parameter against a lexical name of its block; against a `var` only when the parameter is a pattern | 14.15.1, B.3.4 |
//! | a function | its parameters against the lexical names at the top of its body; against each other in strict code, with a pattern, a default value or a rest, and in an arrow function or a method | 15.2.1, 15.3.1, 15.4.1, 15.5.1 |
//!
//! Two things are no declaration here:
//!
//! - The `var` that a sloppy function in a block makes (Annex B.3.2.1). It is made only where it is
//!   no error, so `{ function f() {} } let f;` is valid, and so is `{ function f() {} } { var f; }`.
//! - The function of `if (x) function f() {}`: it stands in a block of its own (B.3.3).
//!
//! `oxc_semantic` 0.165.1 has one symbol for the block function and for that `var`. So it reports a
//! redeclaration for valid programs: `{ function f() {} } let f;`, also with a `const` or a `class`
//! (`tests/redeclare.rs`; up to 0.164.0 with a `var` too, and it missed some errors).
//! [`declaration_errors`] takes such a report only for a conflict that the walk finds
//! too; every compile looks at the conflicts of its own scope pass (`Builder::redeclared`).

use ep9_mem::{AVec, Arena};
use oxc_ast::ast::Program;
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::Scoping;

use super::collect::Builder;
use super::{BindingId, BindingKind, NameId, ScopeId, ScopeKind};
use crate::buffers::with_compile_arena;
use crate::{ByteSpan, CompileError, EarlyErrors};

/// Two declarations of one name that may not stand together: the names in them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Conflict {
    name: NameId,
    /// The one that comes first in the text.
    first: ByteSpan,
    second: ByteSpan,
}

/// A `var` in a block, a loop, a `switch` or a `catch`.
#[derive(Clone, Copy)]
pub(super) struct NestedVar {
    /// The scope it stands in.
    scope: ScopeId,
    name: NameId,
    span: ByteSpan,
}

/// What the walk keeps for the rule.
pub(super) struct Conflicts<'ar> {
    /// At most a few for each declaration.
    found: AVec<'ar, Conflict>,
    /// Until the end of the walk.
    nested_vars: AVec<'ar, NestedVar>,
    /// Two parameters of one name, until the end of the parameter list says if they are an error.
    pub(super) parameters: AVec<'ar, Conflict>,
}

impl<'ar> Conflicts<'ar> {
    pub(super) fn new(arena: &'ar Arena, nested_vars: usize) -> Self {
        let mut nv = Vec::new_in(arena);
        if nested_vars > 0 {
            let _ = nv.try_reserve(nested_vars);
        }
        Self {
            found: Vec::new_in(arena),
            nested_vars: nv,
            parameters: Vec::new_in(arena),
        }
    }
}

impl Conflict {
    /// The names at `a` and `b` may not stand together.
    fn new(name: NameId, a: ByteSpan, b: ByteSpan) -> Self {
        let (first, second) = if a.start <= b.start { (a, b) } else { (b, a) };
        Self {
            name,
            first,
            second,
        }
    }
}

impl Builder<'_, '_> {
    #[cold]
    #[inline(never)]
    fn conflict(&mut self, name: NameId, a: ByteSpan, b: ByteSpan) {
        self.conflicts.found.push(Conflict::new(name, a, b));
    }

    /// `scope` has the binding `old`, and `new` declares its name again there: is it an error?
    /// `merged`: the two are one binding. Those are errors too at the top of a module, where a
    /// function is lexical. For two parameters the end of the list decides, and for two functions
    /// of a block [`Builder::block_function_again`].
    #[cold]
    #[inline(never)]
    pub(super) fn declared_again(
        &mut self,
        old: BindingId,
        kind: BindingKind,
        span: Option<ByteSpan>,
        merged: bool,
    ) {
        use BindingKind as K;
        let binding = &self.bindings[old.index()];
        // Without a place in the text it is a name that no text spells.
        let (Some(first), Some(second)) = (binding.span, span) else {
            return;
        };
        let name = binding.name;
        match (binding.kind, kind) {
            (K::Parameter, K::Parameter) => self.conflicts.parameters.push(Conflict {
                name,
                first,
                second,
            }),
            (K::BlockFunction, K::BlockFunction)
            | (K::PrivateName { .. }, K::PrivateName { .. })
            | (K::Var, K::Var) => {}
            _ if merged && self.scopes[binding.scope.index()].kind != ScopeKind::Module => {}
            _ => self.conflict(name, first, second),
        }
    }

    /// A block has the function `b`, and the function with the name at `span` declares its name
    /// again. `plain`: that one is no async and no generator function. (After an async or a generator
    /// function that is not the first one there is an error already: no need to look for it.)
    #[cold]
    #[inline(never)]
    pub(super) fn block_function_again(&mut self, b: BindingId, span: ByteSpan, plain: bool) {
        let binding = &self.bindings[b.index()];
        let (name, Some(first)) = (binding.name, binding.span) else {
            return;
        };
        // The functions of a scope stand in the order of the text, each one before its name.
        let functions = &self.scopes[binding.scope.index()].hoisted_functions;
        let after =
            functions.partition_point(|&(_, f)| self.functions[f.index()].span.start < first.start);
        let first_is_plain = after.checked_sub(1).is_some_and(|i| {
            let f = &self.functions[functions[i].1.index()];
            !f.is_async && !f.is_generator
        });
        if self.strict || !plain || !first_is_plain {
            self.conflict(name, first, span);
        }
    }

    /// The parameter list of a function ends: its two parameters of one name are those from `base`
    /// on. `unique`: they are an error.
    #[inline]
    pub(super) fn end_parameters(&mut self, base: usize, unique: bool) {
        if self.conflicts.parameters.len() > base {
            self.repeated_parameters(base, unique);
        }
    }

    #[cold]
    #[inline(never)]
    fn repeated_parameters(&mut self, base: usize, unique: bool) {
        if unique {
            self.conflicts
                .found
                .extend_from_slice(&self.conflicts.parameters[base..]);
        }
        self.conflicts.parameters.truncate(base);
    }

    /// A `var` stands in `scope`, which is not the scope that gets it.
    ///
    /// Without the ids of `oxc_semantic` the text is one that the recognizer took, so no `var` of it
    /// is an error (`recognize/names.rs`, `Names::close`). Only debug builds look again.
    #[inline]
    pub(super) fn nested_var(&mut self, scope: ScopeId, name: NameId, span: ByteSpan) {
        if self.ids.is_some() || cfg!(any(test, debug_assertions)) {
            let var = NestedVar { scope, name, span };
            self.conflicts.nested_vars.push(var);
        }
    }

    /// The walk is over. Each `var` in a block against the lexical names of the scopes around it, up
    /// to its var scope: one conflict, with the innermost one.
    ///
    /// The ids of a scope and of all scopes in it stand next to each other. So with both lists in the
    /// order of function, name and scope, the scopes around a `var` that have its name are a stack.
    /// A walk up from each `var` would take a time of `var` names x depth.
    #[inline]
    pub(super) fn end_nested_vars(&mut self) {
        if !self.conflicts.nested_vars.is_empty() {
            self.nested_vars_in_lexical_scopes();
        }
    }

    #[inline(never)]
    fn nested_vars_in_lexical_scopes(&mut self) {
        let arena = self.arena;
        let mut vars = std::mem::replace(&mut self.conflicts.nested_vars, Vec::new_in(arena));
        let place = |s: ScopeId, name: NameId| (self.scopes[s.index()].function, name, s);
        // Per name: one of `vars` has it, and a lexical name of a block too.
        let mut in_both: AVec<'_, Option<bool>> = Vec::with_capacity_in(self.names.len(), arena);
        in_both.resize(self.names.len(), None);
        for var in &vars {
            in_both[var.name.index()] = Some(false);
        }
        let mut lexical = Vec::new_in(arena);
        for (i, binding) in self.bindings.iter().enumerate() {
            let (b, scope, name) = (BindingId::of(i), binding.scope, binding.name);
            if in_both[name.index()].is_some()
                && self.stops_var(scope, b)
                && !gets_vars(self.scopes[scope.index()].kind)
            {
                in_both[name.index()] = Some(true);
                lexical.push((place(scope, name), b));
            }
        }
        if lexical.is_empty() {
            return;
        }
        vars.retain(|v| in_both[v.name.index()] == Some(true));
        lexical.sort_unstable();
        // Two of one name in one scope: the first one counts.
        lexical.dedup_by_key(|&mut (place, _)| place);
        vars.sort_unstable_by_key(|v| place(v.scope, v.name));
        // Per scope: the first id after those of the scopes in it.
        let mut end = Vec::with_capacity_in(self.scopes.len(), arena);
        end.extend(1..=self.scopes.len());
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if let Some(parent) = scope.parent {
                end[parent.index()] = end[parent.index()].max(end[i]);
            }
        }

        let mut rest = lexical.into_iter().peekable();
        let mut around = Vec::new_in(arena);
        for var in vars {
            let at = place(var.scope, var.name);
            while let Some(l) = rest.next_if(|&(place, _)| place <= at) {
                around.push(l);
            }
            // One that is not around this `var` is around none of the later ones.
            let holds = |(function, name, scope): (_, _, ScopeId)| {
                (function, name) == (at.0, at.1) && var.scope.index() < end[scope.index()]
            };
            while around.pop_if(|&mut (place, _)| !holds(place)).is_some() {}
            if let Some(&(_, b)) = around.last() {
                let lexical = self.bindings[b.index()].span.unwrap_or(var.span);
                let conflict = Conflict::new(var.name, lexical, var.span);
                self.conflicts.found.push(conflict);
            }
        }
    }

    /// A `var` with the name of `b` that goes through its scope `s` is an error. B.3.4: not for a
    /// simple `catch` parameter.
    pub(super) fn stops_var(&self, s: ScopeId, b: BindingId) -> bool {
        match self.bindings[b.index()].kind {
            BindingKind::Let
            | BindingKind::Const
            | BindingKind::Using
            | BindingKind::Class
            | BindingKind::BlockFunction => true,
            BindingKind::CatchParameter => self.scope_extra[s.index()].catch_pattern,
            _ => false,
        }
    }

    /// The block of a `catch` has no lexical name of the parameter.
    pub(super) fn end_catch(&mut self, catch: ScopeId, block: ScopeId) {
        for i in 0..self.scopes[catch.index()].bindings.len() {
            let p = self.scopes[catch.index()].bindings[i];
            let name = self.bindings[p.index()].name;
            if let Some(b) = self.own(block, name) {
                self.conflict_of(p, b);
            }
        }
    }

    /// The names at `a` and `b` may not stand together.
    #[cold]
    #[inline(never)]
    pub(super) fn conflict_of(&mut self, a: BindingId, b: BindingId) {
        let [a, b] = [a, b].map(|b| &self.bindings[b.index()]);
        if let (Some(first), Some(second)) = (a.span, b.span) {
            self.conflict(a.name, first, second);
        }
    }

    /// The conflicts of the text as an error, those that come first in the text first.
    #[inline]
    pub(super) fn redeclared(&mut self, source: &str) -> Result<(), CompileError> {
        if self.conflicts.found.is_empty() {
            return Ok(());
        }
        Err(self.redeclared_error(source))
    }

    #[cold]
    #[inline(never)]
    fn redeclared_error(&mut self, source: &str) -> CompileError {
        let mut found = std::mem::replace(&mut self.conflicts.found, Vec::new_in(self.arena));
        found.sort_by_key(|c| (c.second.start, c.first.start));
        let errors = found.iter().map(|c| self.message(source, c));
        EarlyErrors::at(source, errors).into()
    }

    /// The text of V8 for such an error, and the place that `oxc_semantic` gives to it.
    fn message(&self, source: &str, c: &Conflict) -> (String, Option<ByteSpan>) {
        let name = self.names.get(c.name);
        let places = (c.first.start as usize, c.second.start as usize);
        let text = crate::syntax_text::redeclared(source, name, places);
        (text, Some(c.first))
    }
}

/// Whether a scope of this kind gets the `var` names of the blocks in it.
fn gets_vars(kind: ScopeKind) -> bool {
    use ScopeKind as K;
    matches!(
        kind,
        K::Script | K::Module | K::Eval | K::Function | K::FunctionBody | K::StaticBlock
    )
}

/// The early errors of `program` from the reports `reports` of `oxc_semantic`: all of them, but a
/// redeclaration of a name counts only for a [`Conflict`]. `ids`: from the same run.
///
/// # Errors
///
/// The errors, in the order of the reports. Or a limit: the walk of the scope pass stopped.
#[cold]
pub(crate) fn declaration_errors<'d>(
    source: &str,
    program: &Program<'_>,
    ids: &Scoping,
    reports: impl Iterator<Item = &'d OxcDiagnostic>,
) -> Result<(), CompileError> {
    let reports: Vec<&OxcDiagnostic> = reports.collect();
    // TS has other rules (overloads, types), and no scope pass.
    let typescript = program.source_type.is_typescript();
    if typescript || !reports.iter().any(|d| redeclaration(d).is_some()) {
        return if reports.is_empty() {
            Ok(())
        } else {
            Err(crate::early_errors(source, reports.into_iter()).into())
        };
    }
    let module = program.source_type.is_module();
    let buffers = super::ScopeAnalysis::default();
    with_compile_arena(|arena| {
        let mut builder = Builder::new(arena, Some(ids), module, crate::AST_CAP, None, buffers);
        builder.collect(program);
        builder.stopped(source)?;

        // By name and place: the names that the text declares, and the conflicts.
        let mut declared: AVec<'_, (NameId, u32)> = Vec::new_in(arena);
        declared.extend(builder.declared_names());
        declared.sort_unstable();
        let mut found = std::mem::replace(&mut builder.conflicts.found, Vec::new_in(arena));
        found.sort_by_key(|c| (c.name, c.second.start, c.first.start));
        let mut errors = Vec::new();
        let mut none_left = found.is_empty();
        for d in reports {
            let Some((name, at)) = redeclaration(d) else {
                errors.push(crate::error_of(source, d));
                continue;
            };
            let name = builder.name_id(name);
            let place = |start: u32| name.map(|n| (n, start));
            let i = declared.partition_point(|&d| Some(d) < place(at.start));
            let of_name = |n: NameId, start: u32| Some(n) == name && start < at.end;
            if !declared.get(i).is_some_and(|&(n, start)| of_name(n, start)) {
                // Of a class member or a `__proto__`.
                errors.push(crate::error_of(source, d));
                continue;
            }
            let i = found.partition_point(|c| Some((c.name, c.second.start)) < place(at.start));
            if let Some(c) = found.get(i).filter(|c| of_name(c.name, c.second.start)) {
                errors.push(builder.message(source, c));
                none_left = true;
            }
        }
        if !none_left {
            found.sort_by_key(|c| (c.second.start, c.first.start));
            errors.extend(found.iter().map(|c| builder.message(source, c)));
        }
        if errors.is_empty() {
            return Ok(());
        }
        Err(EarlyErrors::at(source, errors.into_iter()).into())
    })
}

/// The name and the place of the second declaration, if `d` is the report of a redeclaration. Also
/// for two private members of a class and two `__proto__` of an object literal.
fn redeclaration(d: &OxcDiagnostic) -> Option<(&str, ByteSpan)> {
    let name = d
        .message
        .strip_prefix("Identifier `")?
        .strip_suffix("` has already been declared")?;
    let second = d.labels.get(1)?;
    let start = second.offset();
    let end = start.saturating_add(second.len());
    Some((name, ByteSpan { start, end }))
}
