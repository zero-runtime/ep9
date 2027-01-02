//! The units as one program: numbers for all functions, names, scopes and bindings.
//!
//! ```text
//!  unit u, function f   ──> Fun = base[u] + f          the index of `functions`
//!  unit u, string s     ──> Name                       one number for one text in the whole program
//!  unit u, scope s      ──> the cells of its slots     a binding that a closure uses
//!  unit u, module cell  ──> the cell of the export     an import has the cell of the export that it names
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | P1 | An import whose module is outside of the program, or whose name no module gives, has no cell: its value is [`ANY`](crate::value::ANY) |
//! | P2 | `export *` is searched in the order of the requests, each unit once for each name. A cycle ends there |

use ep9_bytecode::{
    CompiledUnit, ExportImportName, Function, FunctionFlags, FunctionKind, ImportName, ScopeFlags,
    ScopeId, UnitString,
};

use crate::LinkUnit;
use crate::builtins::BUILTINS;
use crate::map::Map;

/// The index of a function in the program.
pub(crate) type Fun = u32;
/// The number of a text in the program.
pub(crate) type Name = u32;

/// The names that the step itself needs, in the order of [`FIXED`].
pub(crate) mod name {
    use super::Name;

    /// The elements of an array, the values of a map, what an iterator gives, the value of a promise.
    pub const ELEMENT: Name = 0;
    /// The keys of a map.
    pub const KEY: Name = 1;
    /// The first places of an array that is made with a list.
    pub const PLACES: [Name; 4] = [2, 3, 4, 5];
    pub const LENGTH: Name = 6;
    pub const PROTOTYPE: Name = 7;
    pub const CONSTRUCTOR: Name = 8;
    pub const NEXT: Name = 9;
    pub const DONE: Name = 10;
    pub const VALUE: Name = 11;
    pub const SIZE: Name = 12;
    /// `Symbol.iterator`.
    pub const ITERATOR: Name = 13;
    pub const GLOBAL_THIS: Name = 14;
    pub const RETURN: Name = 15;
}

/// The texts of [`name`]. Those that start with a zero byte are no property names of a program.
const FIXED: [&str; 16] = [
    "\0element",
    "\0key",
    "\u{0}0",
    "\u{0}1",
    "\u{0}2",
    "\u{0}3",
    "length",
    "prototype",
    "constructor",
    "next",
    "done",
    "value",
    "size",
    "\0iterator",
    "globalThis",
    "return",
];

/// The cell of a module binding (`LdaModuleVariable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Binding {
    /// Rule P1.
    Outside,
    /// The export cell `cell` of the unit.
    Cell { unit: u32, cell: u32 },
    /// The namespace object of the unit.
    Namespace(u32),
}

/// One unit in the program.
pub(crate) struct Part<'a> {
    pub unit: &'a CompiledUnit,
    /// The first function.
    pub base: Fun,
    /// The name of each string.
    pub names: Vec<Name>,
    /// The first cell of each scope that has a context, and the parent of its context. `None`: no context.
    pub scopes: Vec<Option<Context>>,
    /// The first cell of the exports (cell 1 of the module).
    pub exports: u32,
    pub export_count: u32,
    /// The import cells, -1 first.
    pub imports: Vec<Binding>,
    /// The part of each module request.
    links: Vec<Option<usize>>,
    /// The entry of each export: of this module, or of another one.
    entries: Map<Name, Entry>,
}

/// An export entry: its index in the module records.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Local(u32),
    Indirect(u32),
}

/// A scope with a context of its own.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Context {
    /// The first cell.
    pub cells: u32,
    pub count: u32,
    /// The scope of the context around it.
    pub outer: Option<ScopeId>,
}

/// The program.
pub(crate) struct Program<'a> {
    pub parts: Vec<Part<'a>>,
    /// The part of each function.
    pub part_of: Vec<u32>,
    pub texts: Vec<&'a UnitString>,
    /// The unit that starts the program, whose exports go to the host.
    pub entry: usize,
}

/// The texts of [`FIXED`] and of the built-ins, which the program borrows.
pub(crate) fn fixed_texts() -> Vec<UnitString> {
    let builtins = BUILTINS.iter().map(|b| b.name);
    FIXED
        .into_iter()
        .chain(builtins)
        .map(UnitString::new)
        .collect()
}

impl<'a> Program<'a> {
    /// The tables of `units`. `cell` gives the next free cells of the heap.
    pub fn new(
        units: &[LinkUnit<'a>],
        entry: usize,
        fixed: &'a [UnitString],
        cell: &mut impl FnMut(u32) -> u32,
    ) -> Program<'a> {
        let mut texts: Vec<&'a UnitString> = Vec::new();
        let mut names: Map<&'a UnitString, Name> = Map::default();
        let mut name_of = |s: &'a UnitString| {
            *names.entry(s).or_insert_with(|| {
                texts.push(s);
                (texts.len() - 1) as Name
            })
        };
        for s in fixed {
            name_of(s);
        }
        let mut parts = Vec::with_capacity(units.len());
        let mut part_of = Vec::new();
        for (u, link) in units.iter().enumerate() {
            let unit: &'a CompiledUnit = link.unit;
            let base = part_of.len() as Fun;
            part_of.resize(part_of.len() + unit.functions.len(), u as u32);
            let mut scopes: Vec<Option<Context>> = Vec::with_capacity(unit.scopes.len());
            for s in unit.scopes.iter() {
                let context = s
                    .flags
                    .contains(ScopeFlags::NEEDS_CONTEXT)
                    .then(|| Context {
                        cells: cell(s.slots.len() as u32),
                        count: s.slots.len() as u32,
                        outer: outer_context(unit, s.outer),
                    });
                scopes.push(context);
            }
            // The cells of a module are numbered from 1 with no gap. A unit from a file may have any number.
            let export_count = unit.module_records.as_ref().map_or(0, |m| {
                let cells = m.local_export_entries.iter();
                let last = cells.map(|e| u32::try_from(e.cell).unwrap_or(0)).max();
                last.unwrap_or(0).min(m.local_export_entries.len() as u32)
            });
            let names: Vec<Name> = unit.strings.iter().map(&mut name_of).collect();
            let mut entries = Map::default();
            if let Some(m) = &unit.module_records {
                for (i, e) in m.indirect_export_entries.iter().enumerate() {
                    entries.insert(names[e.export_name.index()], Entry::Indirect(i as u32));
                }
                for (i, e) in m.local_export_entries.iter().enumerate() {
                    entries.insert(names[e.export_name.index()], Entry::Local(i as u32));
                }
            }
            parts.push(Part {
                unit,
                base,
                names,
                scopes,
                exports: cell(export_count),
                export_count,
                imports: Vec::new(),
                links: link.imports.clone(),
                entries,
            });
        }
        let mut program = Program {
            parts,
            part_of,
            texts,
            entry,
        };
        for u in 0..units.len() {
            let imports = program.imports(u);
            program.parts[u].imports = imports;
        }
        program
    }

    fn imports(&self, u: usize) -> Vec<Binding> {
        let Some(records) = &self.parts[u].unit.module_records else {
            return Vec::new();
        };
        let mut out = vec![Binding::Outside; records.import_entries.len()];
        for e in &records.import_entries {
            let Some(at) = e
                .cell
                .checked_neg()
                .and_then(|c| usize::try_from(c - 1).ok())
            else {
                continue;
            };
            let target = self.link(u, e.module_request);
            let (Some(target), Some(slot)) = (target, out.get_mut(at)) else {
                continue;
            };
            *slot = match e.import_name {
                ImportName::Namespace => Binding::Namespace(target as u32),
                ImportName::Name(n) => {
                    let name = self.parts[u].names[n.index()];
                    self.export(target, name)
                }
            };
        }
        out
    }

    fn link(&self, u: usize, request: u32) -> Option<usize> {
        self.parts[u].links.get(request as usize).copied().flatten()
    }

    /// The binding that the unit `u` exports as `name` (rule P2).
    pub fn export(&self, u: usize, name: Name) -> Binding {
        self.export_from(u, name, &mut Map::default())
    }

    fn export_from(&self, u: usize, name: Name, seen: &mut Map<usize, ()>) -> Binding {
        if seen.insert(u, ()).is_some() {
            return Binding::Outside;
        }
        let part = &self.parts[u];
        let Some(records) = &part.unit.module_records else {
            return Binding::Outside;
        };
        match part.entries.get(&name) {
            Some(&Entry::Local(i)) => {
                let e = &records.local_export_entries[i as usize];
                match u32::try_from(e.cell) {
                    Ok(cell) => Binding::Cell {
                        unit: u as u32,
                        cell,
                    },
                    // The cell of an import (`export { ns }` of `import * as ns`).
                    Err(_) => {
                        let entry = records.import_entries.iter().find(|i| i.cell == e.cell);
                        let target = entry.and_then(|i| self.link(u, i.module_request));
                        target.map_or(Binding::Outside, |t| Binding::Namespace(t as u32))
                    }
                }
            }
            Some(&Entry::Indirect(i)) => {
                let e = &records.indirect_export_entries[i as usize];
                match (self.link(u, e.module_request), e.import_name) {
                    (None, _) => Binding::Outside,
                    (Some(t), ExportImportName::All) => Binding::Namespace(t as u32),
                    (Some(t), ExportImportName::Name(n)) => {
                        self.export_from(t, part.names[n.index()], seen)
                    }
                }
            }
            None => {
                for &request in &records.star_export_entries {
                    if let Some(target) = self.link(u, request) {
                        let found = self.export_from(target, name, seen);
                        if found != Binding::Outside {
                            return found;
                        }
                    }
                }
                Binding::Outside
            }
        }
    }

    /// The program has sloppy `eval` or `with`: code that is no part of a unit can change its variables.
    pub fn dynamic(&self) -> bool {
        self.parts
            .iter()
            .flat_map(|p| p.unit.scopes.iter())
            .any(|s| {
                s.kind == ep9_bytecode::ScopeKind::With
                    || s.flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL)
            })
    }

    pub fn functions(&self) -> u32 {
        self.part_of.len() as u32
    }

    /// The unit of `f` and its number there.
    pub fn at(&self, f: Fun) -> (&Part<'a>, u32) {
        let part = &self.parts[self.part_of[f as usize] as usize];
        (part, f - part.base)
    }

    pub fn function(&self, f: Fun) -> &'a Function {
        let (part, i) = self.at(f);
        &part.unit.functions[i as usize]
    }

    /// The scope of the context that a closure of `f` starts with.
    pub fn context_of(&self, f: Fun) -> Option<ScopeId> {
        let (part, i) = self.at(f);
        outer_context(part.unit, part.unit.functions[i as usize].outer_scope)
    }

    pub fn is_derived(&self, f: Fun) -> bool {
        self.function(f).kind == FunctionKind::DerivedConstructor
    }

    pub fn is_class(&self, f: Fun) -> bool {
        matches!(
            self.function(f).kind,
            FunctionKind::ClassConstructor | FunctionKind::DerivedConstructor
        )
    }

    /// `function*`, `async function` or both.
    pub fn suspends(&self, f: Fun) -> (bool, bool) {
        let flags = self.function(f).flags;
        (
            flags.contains(FunctionFlags::GENERATOR),
            flags.contains(FunctionFlags::ASYNC),
        )
    }
}

/// The first scope from `s` outwards that has a context.
fn outer_context(unit: &CompiledUnit, mut s: Option<ScopeId>) -> Option<ScopeId> {
    while let Some(id) = s {
        let scope = unit.scope(id);
        if scope.flags.contains(ScopeFlags::NEEDS_CONTEXT) {
            return Some(id);
        }
        s = scope.outer;
    }
    None
}
