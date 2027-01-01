//! The merge of the facts of a program: what a training run saw, and what the step says.
//!
//! ```text
//!  slot by slot:   PROFILED record with a state ──> it wins, the whole record
//!                  else the link record
//!  beside it:      kinds of values and results that no run records are filled in from the link record
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | M1 | A profile record that says "never ran" is no record. An operator, a compare and a keyed load say so by a missing `RAN` flag; a T0 without that flag writes the same bits for "int32" and "never ran", so [`Merge::ran`] tells which T0 it was |
//! | M2 | A megamorphic site and a site with the `EXITED` flag stay as the profile has them: a link fact never makes a site narrow that a run saw wide |
//! | M3 | The merge is one pass over both lists of records |
//! | M4 | A type record (`hints`) comes last: it fills a slot that has no other record |
//! | M5 | A function has records only if it ran. So an "int32" of rule M1 wins over a link record that says int32 or another number: the step says so for each sum that may grow, and the run saw how far it does. A line that did not run in a function that did gets a guess that may be too narrow. A link record with another kind stays: a string would have left its bit |

use ep9_facts::{
    FactHeader, FactSnapshot, FactSource, IcState, RAN_KINDS, RecordFlags, RecordMeta, SlotFacts,
    TypeSet,
};

/// The confidence of a record of a run.
pub const PROFILED: u8 = 200;

/// The confidence of an `int32` that may also say "never ran" (rule M1), at a place where no other
/// source has a record.
pub const MAYBE: u8 = 100;

/// The sources for one unit.
#[derive(Clone, Copy, Debug, Default)]
pub struct Merge<'a> {
    /// The facts of a training run.
    pub profile: Option<&'a FactSnapshot>,
    /// The facts of [`crate::link`].
    pub link: Option<&'a FactSnapshot>,
    /// The facts of the types of a TypeScript source. Nothing makes them yet.
    pub hints: Option<&'a FactSnapshot>,
    /// Rule M1: the profile has the `RAN` flag.
    pub ran: bool,
}

/// The one snapshot of a unit that a build reads. `None`: no source has the unit.
#[must_use]
pub fn merge(sources: &Merge<'_>) -> Option<FactSnapshot> {
    let any = sources.profile.or(sources.link).or(sources.hints)?;
    let source = if sources.profile.is_some() {
        FactSource::Profiled
    } else {
        FactSource::Hinted
    };
    let mut out = FactSnapshot::new(FactHeader {
        source,
        ..*any.header()
    });
    // The lowest source first: a later record takes its place (rule M3).
    for s in [sources.hints, sources.link].into_iter().flatten() {
        for (key, facts, meta) in s.records_with_meta() {
            put(&mut out, key.function, key.slot, facts.clone(), meta);
        }
    }
    for (key, facts, meta) in sources
        .profile
        .into_iter()
        .flat_map(|s| s.records_with_meta())
    {
        let exited = meta.flags.contains(RecordFlags::EXITED);
        if !exited && !saw(facts, meta.flags, sources.ran) {
            if !sources.ran && may_be_int32(facts, out.get(key.function, key.slot)) {
                let mut facts = facts.clone();
                if let Some(said) = out.get(key.function, key.slot) {
                    fill(&mut facts, said);
                }
                let meta = RecordMeta {
                    flags: meta.flags,
                    confidence: MAYBE,
                };
                put(&mut out, key.function, key.slot, facts, meta);
            }
            continue;
        }
        let mut facts = facts.clone();
        if !exited && let Some(said) = out.get(key.function, key.slot) {
            fill(&mut facts, said);
        }
        let meta = RecordMeta {
            flags: meta.flags,
            confidence: PROFILED,
        };
        put(&mut out, key.function, key.slot, facts, meta);
    }
    Some(out)
}

fn put(out: &mut FactSnapshot, function: u32, slot: u32, facts: SlotFacts, meta: RecordMeta) {
    // Each record came from a snapshot, so it keeps the rules of the format.
    let _ = out.insert_with(function, slot, facts, meta);
}

/// Rule M1.
fn saw(facts: &SlotFacts, flags: RecordFlags, ran: bool) -> bool {
    if RAN_KINDS.contains(&facts.kind()) && ran {
        return flags.contains(RecordFlags::RAN);
    }
    let known = |s: IcState| s != IcState::Uninitialized;
    match facts {
        SlotFacts::Call(c) => known(c.callees.state),
        SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p) | SlotFacts::DefineNamedOwn(p) => {
            known(p.state)
        }
        SlotFacts::StoreKeyed(k) => known(k.property.state) || !k.kinds.is_empty(),
        SlotFacts::LoadKeyed(k) => !k.kinds.is_empty(),
        // More than the bit that is always there.
        SlotFacts::BinaryOp(h) => *h != ep9_facts::BinaryHint::INT32,
        SlotFacts::CompareOp(h) => *h != ep9_facts::CompareHint::INT32,
        SlotFacts::Literal(l) => l.count > 0,
        SlotFacts::InstanceOf(t) => known(t.state),
        SlotFacts::CloneObject(c) => known(c.state),
        _ => true,
    }
}

/// Rule M5: the record of a run that says "int32" or "never ran", beside what the step says.
fn may_be_int32(facts: &SlotFacts, said: Option<&SlotFacts>) -> bool {
    use ep9_facts::{BinaryHint, CompareHint, ElementsKind, KeyedHint};
    match (facts, said) {
        (SlotFacts::BinaryOp(_) | SlotFacts::CompareOp(_), None) => true,
        (SlotFacts::BinaryOp(_), Some(SlotFacts::BinaryOp(l))) => {
            (BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW | BinaryHint::NUMBER).contains(*l)
        }
        (SlotFacts::CompareOp(_), Some(SlotFacts::CompareOp(l))) => {
            (CompareHint::INT32 | CompareHint::NUMBER).contains(*l)
        }
        (SlotFacts::LoadKeyed(k), Some(SlotFacts::LoadKeyed(l))) => {
            k.hint == KeyedHint::ARRAY
                && l.hint == KeyedHint::ARRAY
                && l.kinds.kinds().any(|k| k == ElementsKind::PackedInt32)
        }
        _ => false,
    }
}

/// The parts of a record that no run fills in.
fn fill(facts: &mut SlotFacts, said: &SlotFacts) {
    let add = |to: &mut TypeSet, from: TypeSet| {
        if to.is_empty() {
            *to = from;
        }
    };
    match (facts, said) {
        (SlotFacts::Call(p), SlotFacts::Call(l)) => add(&mut p.result, l.result),
        (SlotFacts::LoadNamed(p), SlotFacts::LoadNamed(l))
        | (SlotFacts::StoreNamed(p), SlotFacts::StoreNamed(l))
        | (SlotFacts::DefineNamedOwn(p), SlotFacts::DefineNamedOwn(l)) => {
            add(&mut p.values, l.values);
        }
        (SlotFacts::LoadKeyed(p), SlotFacts::LoadKeyed(l))
        | (SlotFacts::StoreKeyed(p), SlotFacts::StoreKeyed(l)) => {
            add(&mut p.property.values, l.property.values);
        }
        (SlotFacts::LoadGlobal(p), SlotFacts::LoadGlobal(l)) => add(&mut p.values, l.values),
        _ => {}
    }
}
