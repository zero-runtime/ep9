//! What a link of a unit asks of a live shape (`unit_links.rs`): does the shape do at a site what the site's row
//! says? The answer comes from the shape, the prototype chain and the 2 global records as they are now, by the
//! name of the site, not from an inline cache: a site that never ran can be asked too.
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | The questions are those of the cases of this file (`load_case`, `store_pre`, `store_case_after`, `global_case`): a yes here is a case there, with the same place |
//! | C2 | A field may take more values than the row says, never fewer |
//! | C3 | A field with no second store yet has no store case, so its row is no claim yet |
//! | C4 | A chain counts only with a validity cell that is there and valid. T0 makes the cell when it records its case. A site at a chain with no cell yet is true and has no cell: a site that did not run yet says nothing against the shape |
//! | C6 | The same for a store that adds a field: with no next shape yet it is true and names none |
//! | C5 | Nothing here allocates, runs JS or changes a cell |

use std::collections::BTreeMap;

use ep9_bytecode::{Opcode, OperandKind};

use super::{
    Chain, adds_past, cacheable_key, chain_cell_seen, exotic_name, field_location, int32_of, smi,
    walk,
};
use crate::atoms::Atom;
use crate::feedback;
use crate::frame::UNDEFINED;
use crate::kinds as kind;
use crate::object::{self, attr, cell, rd};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, rep};
use crate::unit::FunctionInfo;
use crate::validity;

/// The kind of a named site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Site {
    /// `o.name`.
    Load,
    /// `o.name = v`.
    Store,
    /// A field of a literal or of a class.
    Define,
}

/// True if `place` is the place of the handler `at`, and a field with the representation `r` takes what the
/// kind of `place` says (rule C2).
fn takes(place: i32, at: u64, r: i32) -> bool {
    let k = place & smi::KIND_MASK;
    smi::plain(place) == int32_of(at)
        && (r == rep::ANY
            || match k {
                smi::FIELD_INT32_IN_OBJECT | smi::FIELD_INT32_OUT_OF_LINE => {
                    r == rep::INT32 || r == rep::DOUBLE
                }
                smi::FIELD_NUMBER_IN_OBJECT | smi::FIELD_NUMBER_OUT_OF_LINE => r == rep::DOUBLE,
                smi::FIELD_HEAP_IN_OBJECT | smi::FIELD_HEAP_OUT_OF_LINE => r == rep::HEAP,
                _ => false,
            })
}

/// True if a site may look at the storage of `s` for `name`, and the answer is all.
fn plain_shape(rt: &Runtime, s: u64, name: u64) -> bool {
    cacheable_key(name) && !shape::is_dictionary(s) && !exotic_name(rt, shape::object_kind(s), name)
}

/// Objects of the shape `s` have the data property `name` at `place`, and `site` may read or write it there.
pub(crate) fn own(rt: &Runtime, s: u64, name: u64, site: Site, place: i32) -> bool {
    if !plain_shape(rt, s, name) {
        return false;
    }
    let Some(f) = shape::lookup(rt, s, name) else {
        return false;
    };
    let (d, a) = (f.details, f.details.attrs());
    let at = field_location(s, usize::from(d.field()));
    match site {
        Site::Load => a & shape::ACCESSOR == 0 && place == int32_of(at),
        // Rule C3.
        Site::Store => {
            a & shape::ACCESSOR == 0
                && a & attr::WRITABLE != 0
                && !d.is_const()
                && takes(place, at, d.rep())
        }
        Site::Define => a == attr::DEFAULT && !d.is_const() && takes(place, at, d.rep()),
    }
}

/// The chain that a site asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chained {
    /// The prototype that it starts at. It says which chain this is when there is no cell.
    pub(crate) first: u64,
    /// The holder; `0` for a missing property.
    pub(crate) holder: u64,
    /// The validity cell. `None`: the chain has none (rule C4).
    pub(crate) valid: Option<u64>,
}

/// The valid cell of the chain that starts at `p` (rule C4).
fn valid_chain(rt: &Runtime, p: u64) -> Option<u64> {
    Some(chain_cell_seen(rt, p)).filter(|&c| validity::is_valid(c))
}

/// The same for a load that finds `holder`.
fn chained(rt: &Runtime, p: u64, holder: u64) -> Chained {
    Chained {
        first: p,
        holder,
        valid: valid_chain(rt, p),
    }
}

/// Objects of the shape `s` get `name` from a data field at `place` of a prototype.
pub(crate) fn proto(rt: &Runtime, s: u64, name: u64, place: i32) -> Option<Chained> {
    if !plain_shape(rt, s, name) || shape::lookup(rt, s, name).is_some() {
        return None;
    }
    let p = shape::proto(s);
    match walk(rt, p, name) {
        Chain::Data(holder, at, _) if int32_of(at) == place => Some(chained(rt, p, holder)),
        _ => None,
    }
}

/// The same for a string, which has `length` and its characters itself.
pub(crate) fn of_string(rt: &Runtime, name: u64, place: i32) -> Option<Chained> {
    if !cacheable_key(name) || name == rt.atom(Atom::Length) {
        return None;
    }
    let p = rt.root(Root::StringPrototype);
    match walk(rt, p, name) {
        Chain::Data(holder, at, _) if int32_of(at) == place => Some(chained(rt, p, holder)),
        _ => None,
    }
}

/// What `holder` has in its own data field `name`.
pub(crate) fn value_in(holder: u64, name: u64) -> Option<u64> {
    let (v, a) = object::own_get(holder, name)?;
    (a & attr::ACCESSOR == 0).then_some(v)
}

/// No object on the chain of the shape `s` has `name`.
pub(crate) fn missing(rt: &Runtime, s: u64, name: u64) -> Option<Chained> {
    if !plain_shape(rt, s, name) || shape::lookup(rt, s, name).is_some() {
        return None;
    }
    let p = shape::proto(s);
    matches!(walk(rt, p, name), Chain::Missing).then(|| chained(rt, p, 0))
}

/// `site` adds `name` at `place` to an ordinary object of the shape `s`: the next shape (rule C6), and the chain if
/// the site asks it.
pub(crate) fn add(
    rt: &Runtime,
    s: u64,
    name: u64,
    site: Site,
    place: i32,
) -> Option<(Option<u64>, Option<Chained>)> {
    let known = plain_shape(rt, s, name)
        && shape::object_kind(s) == kind::OBJECT.get()
        && shape::flags(s) & shape::flag::UNIQUE == 0
        && shape::is_extensible(s)
        && shape::lookup(rt, s, name).is_none();
    if !known || site == Site::Load {
        return None;
    }
    let chain = if site == Site::Store {
        let p = shape::proto(s);
        if !adds_past(walk(rt, p, name)) {
            return None;
        }
        Some(chained(rt, p, 0))
    } else {
        None
    };
    let n = shape::count(s);
    let to = shape::child_of(s, name, attr::DEFAULT);
    let good = to.is_none_or(|to| {
        let d = shape::details_at(to, n);
        usize::from(d.field()) == n && takes(place, field_location(to, n), d.rep())
    });
    good.then_some((to, chain))
}

/// True if a global site may use a binding with the attributes `a`.
fn usable(a: i32, store: bool) -> bool {
    a & shape::ACCESSOR == 0 && (!store || a & attr::WRITABLE != 0)
}

/// The field of `name` in a global record of the shape `s`, if it is at `place`.
fn binding(rt: &Runtime, s: u64, name: u64, store: bool, place: i32) -> bool {
    shape::lookup(rt, s, name).is_some_and(|f| {
        let d = f.details;
        usable(d.attrs(), store)
            && int32_of(field_location(s, usize::from(d.field()))) == place
            // A store does not look at the value.
            && (!store || (d.rep() == rep::ANY && !d.is_const()))
    })
}

/// The lexical record has the binding `name` at `place`: its shape.
pub(crate) fn lexical(rt: &Runtime, name: u64, store: bool, place: i32) -> Option<u64> {
    let s = shape::shape_of(rt.root(Root::Lexical));
    (cacheable_key(name) && !shape::is_dictionary(s) && binding(rt, s, name, store, place))
        .then_some(s)
}

/// The global object has the data property `name` at `place`, and the lexical record has no such binding: the
/// shapes of the 2.
pub(crate) fn global(rt: &Runtime, name: u64, store: bool, place: i32) -> Option<(u64, u64)> {
    let l = shape::shape_of(rt.root(Root::Lexical));
    let s = shape::shape_of(rt.global());
    let known = cacheable_key(name)
        && !shape::is_dictionary(l)
        && !shape::is_dictionary(s)
        && shape::lookup(rt, l, name).is_none()
        && binding(rt, s, name, store, place);
    known.then_some((s, l))
}

/// The keys of the cases that the entry of the slot `i` of the vector `v` has.
pub(crate) fn keys(v: u64, i: u32) -> Vec<u64> {
    let key = feedback::key(v, i);
    match super::state(v, i) {
        super::State::Monomorphic => vec![key],
        super::State::Polymorphic(_) => {
            let p = cell(feedback::value(v, i));
            let all = (0..super::POLY_CASES).map(|c| rd(p, super::case_key_off(c)));
            all.filter(|&k| k != UNDEFINED).collect()
        }
        _ => Vec::new(),
    }
}

/// True for an opcode whose slot belongs to a name ([`super::init_vector`]).
const fn is_named(op: Opcode) -> bool {
    matches!(
        op,
        Opcode::GetNamedProperty
            | Opcode::GetNamedPropertyFromSuper
            | Opcode::GetNamedPropertyStar
            | Opcode::SetNamedProperty
            | Opcode::DefineNamedOwnProperty
            | Opcode::LdaGlobal
            | Opcode::LdaGlobalInsideTypeof
            | Opcode::StaGlobal
            | Opcode::GetIterator
    )
}

/// The name of each named and global site of `fi`, by its slot; no slot of 2 names.
pub(crate) fn names(fi: &FunctionInfo) -> BTreeMap<u32, u64> {
    let mut out = BTreeMap::new();
    let mut two = Vec::new();
    for insn in crate::tier::FunctionRef::of(fi).instructions() {
        let count = insn.operand_count();
        let slot = (0..count).find(|&j| insn.operand_kind(j) == OperandKind::Slot);
        let Some(slot) = slot.filter(|_| is_named(insn.opcode)) else {
            continue;
        };
        let (slot, name) = (
            insn.unsigned(slot),
            super::site_name(fi, insn.opcode, &insn),
        );
        if *out.entry(slot).or_insert(name) != name {
            two.push(slot);
        }
    }
    for slot in two {
        out.remove(&slot);
    }
    out
}
