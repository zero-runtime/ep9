//! The scope pass of one function that compiles alone (`one.rs`): the function stands in scopes
//! that a unit has, not in an AST.
//!
//! ```text
//! unit                                      analysis
//!   scope 0 <- .. <- the stub's outer scope   scopes 0..n, all of function 0 (it never runs)
//!        slots: name, mode                        bindings, each one in its context slot, for
//!                                                 the names that the text of the function has
//!                                             function 1, its scopes, its functions (the walk)
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | O1 | A name that the function uses from outside is in a slot of an outer scope, or no scope of the text declares it (then the lookup is dynamic below a `with` or a sloppy direct eval, else global) | The compile of the unit saw every use, also in the skipped bodies (`recognize` R3) |
//! | O2 | A slot whose name is no word of the text gets no binding: nothing here can use it. A walk that adds a binding to an outer scope has met a unit that breaks O1: no answer | The slots are of contexts that exist. The work for a short function does not grow with the names around it |
//! | O3 | A binding of an outer scope belongs to another function. In eval code a reference to it has a hole check exactly when the binding has a TDZ (`resolve.rs` T5). The mode of the slot tells it, but for a `Var` slot: the notes of the stub do (`lazy_unit.rs` L8). In a file the notes also name the slots with a TDZ that need no check here (L9): the binding of such a slot has none | Q2 |
//! | O5 | An import and an exported name of a module are bindings of its first scope with a module cell and no slot | The scope of the unit does not list them. The records of the module have the name and the cell, and the notes of the stub the rest (L11) |
//! | O4 | A slot of the first scope of a script is no context slot: its binding is global | The scope lists the declarations of the script. In strict code an assignment to a name that the script declares has other code than one to a free name (`bytecodegen/lookup.rs`) |

use ep9_bytecode::{EVAL_EXT_BINDING, ScopeFlags, VariableMode};
use oxc_ast::ast::{ArrowFunctionExpression, Function};
use oxc_semantic::Scoping;

use super::{BindingKind, EvalKind, FunctionKind, ScopeAnalysis, ScopeKind, collect};
use crate::{AST_CAP, recognize::Skipped};

/// The function to compile, in the AST of its text.
#[derive(Clone, Copy)]
pub(crate) enum One<'a> {
    /// A function that is no arrow function, and what it is in the unit.
    Function(&'a Function<'a>, FunctionKind),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

/// The scopes around the function, the root first, with the slots that the function can use: a copy,
/// for the thread that has the job. [`Outer::clear`] keeps the buffers for the next function.
#[derive(Default)]
pub(crate) struct Outer {
    pub(super) scopes: Vec<OuterScope>,
    /// The slots with a binding, scope by scope and in their order.
    slots: Vec<OuterSlot>,
    /// O5. In ascending order.
    cells: Vec<OuterCell>,
    /// The names of `slots` and `cells`, one after the other.
    names: String,
    /// The unit's code is strict.
    pub(crate) strict: bool,
    /// The function is a declaration.
    pub(crate) declared: bool,
    /// The nearest `this` slot is the one of a derived constructor.
    pub(super) this_has_tdz: bool,
}

#[derive(Clone, Copy)]
pub(super) struct OuterScope {
    pub(super) kind: ScopeKind,
    pub(super) strict: bool,
    pub(super) sloppy_eval: bool,
    pub(super) parameter_env: bool,
    pub(super) needs_context: bool,
    /// Its part of [`Outer::slots`].
    start: usize,
    end: usize,
}

struct OuterCell {
    cell: i32,
    /// Its name is `start..end` of [`Outer::names`].
    start: usize,
    end: usize,
    kind: BindingKind,
    tdz: bool,
}

struct OuterSlot {
    /// The slot of the context.
    index: u32,
    /// Its name is `start..end` of [`Outer::names`].
    start: usize,
    end: usize,
    kind: BindingKind,
    tdz: bool,
}

/// A slot of a scope around the function.
pub(super) struct Slot<'a> {
    pub(super) index: u32,
    pub(super) name: &'a str,
    pub(super) kind: BindingKind,
    pub(super) tdz: bool,
}

impl Outer {
    /// Slot `index` of the scope that the next [`Outer::add_scope`] adds.
    pub(crate) fn add_slot(&mut self, index: u32, name: &str, mode: VariableMode) {
        let kind = slot_kind(name, mode);
        let start = self.names.len();
        self.names.push_str(name);
        self.slots.push(OuterSlot {
            index,
            start,
            end: self.names.len(),
            kind,
            tdz: kind.has_tdz(),
        });
    }

    /// The name `name` of the module has the cell `cell`, which is above those before it. An import
    /// has a cell below 0. An export is as a `var` until [`Outer::set_cell`].
    pub(crate) fn add_cell(&mut self, cell: i32, name: &str) {
        debug_assert!(self.cells.last().is_none_or(|c| c.cell < cell));
        let start = self.names.len();
        self.names.push_str(name);
        self.cells.push(OuterCell {
            cell,
            start,
            end: self.names.len(),
            kind: if cell < 0 {
                BindingKind::Import
            } else {
                BindingKind::Var
            },
            tdz: cell < 0,
        });
    }

    /// What the note of the stub says of `cell`. `None`: the module has no such name.
    pub(crate) fn set_cell(&mut self, cell: i32, constant: bool, checked: bool) -> Option<()> {
        let i = self.cells.binary_search_by_key(&cell, |c| c.cell).ok()?;
        let c = &mut self.cells[i];
        c.kind = match constant {
            _ if cell < 0 => BindingKind::Import,
            true => BindingKind::Const,
            false => BindingKind::Let,
        };
        c.tdz = checked;
        Some(())
    }

    /// The cells, in the order in which the analysis has their bindings.
    pub(crate) fn cells(&self) -> Vec<i32> {
        self.cells.iter().map(|c| c.cell).collect()
    }

    /// The name, the kind and the TDZ of each cell.
    pub(super) fn cell_names(&self) -> impl Iterator<Item = (&str, BindingKind, bool)> {
        let name = |c: &OuterCell| (c.start, c.end, c.kind, c.tdz);
        self.cells
            .iter()
            .map(name)
            .map(|(start, end, kind, tdz)| (&self.names[start..end], kind, tdz))
    }

    /// A scope of a unit, in the scope that was added before it.
    pub(crate) fn add_scope(&mut self, kind: ep9_bytecode::ScopeKind, flags: ScopeFlags) {
        use ep9_bytecode::ScopeKind as K;
        self.scopes.push(OuterScope {
            kind: match kind {
                K::Eval => ScopeKind::Eval,
                K::Script => ScopeKind::Script,
                K::Module => ScopeKind::Module,
                K::Function => ScopeKind::Function,
                K::Block => ScopeKind::Block,
                K::Catch => ScopeKind::Catch,
                K::With => ScopeKind::With,
                K::Class => ScopeKind::Class,
            },
            strict: flags.contains(ScopeFlags::STRICT),
            sloppy_eval: flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL),
            parameter_env: flags.contains(ScopeFlags::PARAMETER_ENV),
            needs_context: flags.contains(ScopeFlags::NEEDS_CONTEXT),
            start: self.scopes.last().map_or(0, |s| s.end),
            end: self.slots.len(),
        });
    }

    /// The number of scopes.
    pub(crate) fn len(&self) -> usize {
        self.scopes.len()
    }

    /// References to slot `slot` of scope `scope` have a hole check, or have none, which its mode
    /// does not show. After the last scope.
    pub(crate) fn set_tdz(&mut self, scope: usize, slot: u32, tdz: bool) {
        let OuterScope { start, end, .. } = self.scopes[scope];
        let slots = &mut self.slots[start..end];
        // Else it has no binding.
        if let Ok(i) = slots.binary_search_by_key(&slot, |s| s.index) {
            slots[i].tdz = tdz;
            if tdz && slots[i].kind == BindingKind::This {
                let has_this = |s: &OuterScope| {
                    let mut slots = self.slots[s.start..s.end].iter();
                    slots.any(|s| s.kind == BindingKind::This)
                };
                self.this_has_tdz |= self.scopes.iter().rposition(has_this) == Some(scope);
            }
        }
    }

    pub(super) fn slots(&self, scope: &OuterScope) -> impl Iterator<Item = Slot<'_>> {
        self.slots[scope.start..scope.end].iter().map(|s| Slot {
            index: s.index,
            name: &self.names[s.start..s.end],
            kind: s.kind,
            tdz: s.tdz,
        })
    }

    /// No scope, and the buffers of before.
    pub(crate) fn clear(&mut self) {
        self.scopes.clear();
        self.slots.clear();
        self.cells.clear();
        self.names.clear();
        *self = Self {
            scopes: std::mem::take(&mut self.scopes),
            slots: std::mem::take(&mut self.slots),
            cells: std::mem::take(&mut self.cells),
            names: std::mem::take(&mut self.names),
            ..Self::default()
        };
    }

    pub(crate) fn buffer_bytes(&self) -> usize {
        super::bytes_of(&self.scopes)
            + super::bytes_of(&self.slots)
            + super::bytes_of(&self.cells)
            + self.names.capacity()
    }
}

/// The binding of a slot: a kind with the mode of the slot (`bytecodegen::variable_mode`) for
/// which the code of a reference is the same as for the binding that made the slot.
fn slot_kind(name: &str, mode: VariableMode) -> BindingKind {
    match mode {
        VariableMode::Let => BindingKind::Let,
        VariableMode::Const => BindingKind::Const,
        VariableMode::Function => BindingKind::Function,
        VariableMode::Class => BindingKind::Class,
        VariableMode::FunctionName => BindingKind::FunctionName,
        VariableMode::Var => match name {
            "this" => BindingKind::This,
            "new.target" => BindingKind::NewTarget,
            ".home_object" => BindingKind::HomeObject,
            ".callee" => BindingKind::Callee,
            EVAL_EXT_BINDING => BindingKind::EvalExt,
            _ => BindingKind::Var,
        },
    }
}

/// The analysis of `one`, function 1, in the scopes `outer`. `ids`, `buffers`: as for
/// [`collect::Builder::new`]. `skipped`: as for [`super::analyze_eval`]. `None`: O2, or the thread
/// has too little stack.
pub(crate) fn analyze_one<'a>(
    ids: Option<&'a Scoping>,
    outer: &Outer,
    one: One<'a>,
    skipped: &'a Skipped<'a>,
    buffers: ScopeAnalysis,
) -> Option<ScopeAnalysis> {
    let eval = matches!(outer.scopes.first(), Some(s) if s.kind == ScopeKind::Eval);
    crate::buffers::with_compile_arena(|arena| {
        let mut builder = collect::Builder::new(arena, ids, false, AST_CAP, Some(skipped), buffers);
        builder.one_is_declared = outer.declared;
        builder.outer_scopes(outer);
        builder.one(one);
        if builder.too_deep.is_some() {
            return None;
        }
        debug_assert!(
            builder.redeclared("").is_ok(),
            "the recognizer took a redeclaration"
        );
        builder.resolve(eval.then_some(EvalKind::Indirect));
        builder.allocate();
        let mut analysis = builder.finish();
        let same = |(a, b): (&OuterScope, &super::ScopeInfo)| {
            let cells = match a.kind {
                ScopeKind::Module => outer.cells.len(),
                _ => 0,
            };
            a.end - a.start + cells == b.bindings.len()
        };
        if !outer.scopes.iter().zip(&analysis.scopes).all(same) {
            return None;
        }
        analysis.index_class_slots();
        Some(analysis)
    })
}
