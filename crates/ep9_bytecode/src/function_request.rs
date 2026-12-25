//! (A1 EVAL-LAZY, stage 2) The interface to compile ONE function of a lazy unit at its first
//! call. The VM asks, the host's hook calls the front end, and the front end answers with a
//! fragment unit or with "take the whole text".
//!
//! ```text
//! unit U (or a fragment)              fragment unit of function g
//!   function 0   runs                   function 0   never runs (a stub body)
//!   function k   a stub (g) --------->  function 1   g, compiled
//!                                       function 2.. stubs of the functions right inside g
//!   scopes       g's outer chain ---->  scopes       a copy of that chain (Q6), then g's own
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | Q1 | Function 1 has the source range, the kind, the flags, the name, the length and the parameter count of the stub |
//! | Q2 | The bytecode, the handlers, the positions and the feedback slots of function 1 equal those of the eager compile of the whole text, under the map of the ids |
//! | Q3 | `None` is always allowed: the caller compiles the whole text, which also gives the error of a text with one |
//! | Q4 | The answer is a function of the request, so a cache can keep it |
//! | Q5 | A unit with stubs can hold compiled functions too: function 0, function 1 of a fragment, and each function that is probably called as soon as the code around it runs. [`is_stub`] tells them apart. The constants of a stub are notes of the front end for a later request |
//! | Q6 | The copy of the chain has the kinds, the flags, the slots and the modes of the chain. A slot whose name no code of function 1 can use has the name [`BLANK_NAME`]. The functions inside function 1 cannot use it either, so a request into the fragment lacks nothing |
//! | Q7 | A request for function 0 of the unit of a file (code kind `Script` or `Module`): the eager unit of the whole text. The caller has its other entries for eval code |
//! | Q8 | In a file the copy has only the slots whose name code of function 1 can use, with their place in the context ([`CompiledUnit::places`]): the scopes of a large file have thousands of slots, and thousands of its functions run |

use std::cell::OnceCell;

use crate::UnitString;
#[cfg(doc)]
use crate::builder::BLANK_NAME;
use crate::eval_context::EvalContext;
use crate::opcodes::Opcode;
use crate::operand::{FunctionId, ScopeId, StringId};
use crate::unit::{CompiledUnit, Function, ModuleRecords, Scope, VerifiedUnit};

/// One stub of a lazy unit, to compile alone.
#[derive(Clone, Copy, Debug)]
pub struct FunctionRequest<'a> {
    /// The unit that holds the stub: an eval unit with stubs, or a fragment unit. It has the
    /// source text, the stub's source range, kind, flags and name, and its chain of scopes.
    pub unit: &'a CompiledUnit,
    /// The stub. Not 1 of a fragment unit, and 0 only as Q7 says.
    pub function: FunctionId,
    /// What code at the place of `unit`'s function 0 may use: for an eval unit the context of
    /// its compile, for a fragment unit [`FragmentUnit::context`].
    pub context: &'a EvalContext,
    /// The table of `unit`: empty at its first request.
    pub names: &'a SlotNames,
}

/// The slots of the scopes and the module cells of one unit with stubs by their names. The caller of
/// the requests makes an empty table for the unit and keeps it beside it; a request that looks into a
/// scope with many slots, or into a module with many cells, fills it. So a small function below a
/// scope with thousands of names reads some of them.
#[derive(Debug, Default)]
pub struct SlotNames {
    scopes: OnceCell<Vec<Names>>,
    /// Sorted. The place is one in the import entries, then in the local export entries.
    cells: OnceCell<Vec<Named>>,
}

/// The slots of one scope with more than [`SlotNames::FEW`].
#[derive(Debug)]
struct Names {
    scope: ScopeId,
    /// In the order of the names.
    sorted: Vec<Named>,
    /// The slots with a name that no source text spells for a variable (`.home_object`, `#x`).
    hidden: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Named {
    /// The first 8 bytes of the name: they decide most compares.
    start: u64,
    slot: u32,
}

/// Sorts `all` by the names, `text` of a place, and equal names by the place.
fn sort_names<'u>(all: &mut [Named], text: impl Fn(u32) -> &'u [u8]) {
    all.sort_unstable_by(|a, b| {
        let rest = || text(a.slot).cmp(text(b.slot)).then(a.slot.cmp(&b.slot));
        a.start.cmp(&b.start).then_with(rest)
    });
}

/// Adds the places in `sorted` that have a name of `names` to `out`, which is then in ascending
/// order with each place once.
fn find_names<'u, 'n>(
    sorted: &[Named],
    text: impl Fn(u32) -> &'u [u8],
    names: impl Iterator<Item = &'n [u8]>,
    out: &mut Vec<u32>,
) {
    for name in names {
        let start = first_bytes(name);
        let order = |n: &Named| {
            let same = || text(n.slot).cmp(name);
            n.start.cmp(&start).then_with(same)
        };
        let from = sorted.partition_point(|n| order(n).is_lt());
        let same = sorted[from..].iter().take_while(|n| order(n).is_eq());
        out.extend(same.map(|n| n.slot));
    }
    out.sort_unstable();
    out.dedup();
}

impl SlotNames {
    /// A walk of so many slots is as fast as the table.
    pub const FEW: usize = 32;

    /// The slots of `scope`, in ascending order, that have a name of `names` or one that no source
    /// text spells for a variable. `None`: the scope has few slots, or no
    /// request can use the table (then the caller walks them).
    pub fn slots_of<'n>(
        &self,
        unit: &CompiledUnit,
        scope: ScopeId,
        names: impl Iterator<Item = &'n [u8]>,
    ) -> Option<Vec<u32>> {
        if unit.scopes.get(scope.index())?.slots.len() <= Self::FEW {
            return None;
        }
        let all = self.scopes.get_or_init(|| Self::table(unit));
        let of = all.binary_search_by_key(&scope.0, |n| n.scope.0).ok()?;
        let of = &all[of];
        let slots = &unit.scopes[scope.index()].slots;
        let text = |slot: u32| latin1(unit, slots[slot as usize].name.index());
        let mut out = of.hidden.clone();
        find_names(&of.sorted, text, names, &mut out);
        Some(out)
    }

    /// Calls `each` with the import entries of `records` (those of `unit`) and then with its local
    /// export entries, in their order: the local name and the cell. With many of them it is called
    /// only for those that have a name of `names`.
    pub fn cells_of<'n>(
        &self,
        unit: &CompiledUnit,
        records: &ModuleRecords,
        names: impl Iterator<Item = &'n [u8]>,
        mut each: impl FnMut(StringId, i32),
    ) {
        let (imports, exports) = (&records.import_entries, &records.local_export_entries);
        let count = imports.len() + exports.len();
        let entry = |i: usize| match i.checked_sub(imports.len()) {
            None => (imports[i].local_name, imports[i].cell),
            Some(i) => (exports[i].local_name, exports[i].cell),
        };
        let mut call = |i: usize| {
            let (name, cell) = entry(i);
            each(name, cell);
        };
        if count <= Self::FEW {
            return (0..count).for_each(call);
        }
        let text = |i: u32| latin1(unit, entry(i as usize).0.index());
        let all = self.cells.get_or_init(|| {
            let named = |slot| Named {
                start: first_bytes(text(slot)),
                slot,
            };
            let mut all: Vec<_> = (0..count as u32).map(named).collect();
            sort_names(&mut all, text);
            all
        });
        let mut found = Vec::new();
        find_names(all, text, names, &mut found);
        found.into_iter().for_each(|i| call(i as usize));
    }

    fn table(unit: &CompiledUnit) -> Vec<Names> {
        let big = |s: &&(usize, &Scope)| s.1.slots.len() > Self::FEW;
        let scopes: Vec<_> = unit.scopes.iter().enumerate().collect();
        let names = |&(id, scope): &(usize, &Scope)| {
            let mut names = Names {
                scope: ScopeId(id as u32),
                sorted: Vec::with_capacity(scope.slots.len()),
                hidden: Vec::new(),
            };
            for (i, slot) in scope.slots.iter().enumerate() {
                let name = latin1(unit, slot.name.index());
                match name {
                    [] => {}
                    [b, ..] if b.is_ascii() && !is_word_byte(*b) => names.hidden.push(i as u32),
                    _ => names.sorted.push(Named {
                        start: first_bytes(name),
                        slot: i as u32,
                    }),
                }
            }
            let text = |slot: u32| latin1(unit, scope.slots[slot as usize].name.index());
            sort_names(&mut names.sorted, text);
            names
        };
        scopes.iter().filter(big).map(names).collect()
    }
}

/// The bytes of a name; empty for one that is not Latin-1 (no name of a text with stubs).
fn latin1(unit: &CompiledUnit, id: usize) -> &[u8] {
    match unit.strings.get(id) {
        Some(UnitString::Latin1(name)) => name,
        _ => &[],
    }
}

fn first_bytes(name: &[u8]) -> u64 {
    let mut first = [0; 8];
    let n = name.len().min(8);
    first[..n].copy_from_slice(&name[..n]);
    u64::from_be_bytes(first)
}

/// Whether `b` can stand in an ASCII name of a source text.
#[inline(always)]
#[must_use]
pub fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// The answer to a [`FunctionRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FragmentUnit {
    /// The unit: function 1 is the requested function, the functions after it are stubs.
    pub unit: VerifiedUnit,
    /// The context for the requests into this unit. The caller keeps it and gives it back.
    pub context: EvalContext,
}

/// Whether `f` is a stub: `LdaUndefined; Throw`, with no source position. The same code of a
/// source text (`throw undefined`) has positions.
#[must_use]
pub fn is_stub(f: &Function) -> bool {
    f.bytecode == [Opcode::LdaUndefined as u8, Opcode::Throw as u8]
        && f.positions.is_empty()
        && f.register_count == 0
        && f.feedback_slots.is_empty()
        && f.handlers.is_empty()
}
