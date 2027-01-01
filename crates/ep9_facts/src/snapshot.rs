//! [`FactSnapshot`]: the facts of one unit, keyed by (unit hash, function id, slot index),
//! and the validator that checks them against the unit.

use std::collections::{BTreeMap, BTreeSet};

use ep9_bytecode::{
    ABI_VERSION, CompiledUnit, Constant, FeedbackSlotKind, Function, Instructions, Opcode,
};

use crate::bits::{FactSource, RecordFlags};
use crate::facts::{Access, CheckedShapes, FunctionRef, SlotFacts, UnitHash};

/// Why a snapshot or a record was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactError {
    /// The input ends inside a field.
    Truncated,
    /// The first 8 bytes are not [`crate::MAGIC`].
    Magic,
    /// Another schema version: the reader drops the whole snapshot (H35: a unit then loads
    /// without its hints).
    SchemaVersion(u32),
    /// A reserved byte or bit is set.
    Reserved,
    /// `total_size` is not the input length.
    TotalSize,
    /// An undefined tag or enum value.
    BadValue(&'static str),
    /// A second encoding of the same facts: a list out of order, a duplicate, an unreferenced
    /// shape, a UTF-16 string that fits Latin-1.
    NonCanonical(&'static str),
    /// A record breaks a format rule (too many cases, a field outside its shape, ...).
    Invalid(&'static str),
}

impl core::fmt::Display for FactError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            FactError::Truncated => f.write_str("truncated fact snapshot"),
            FactError::Magic => f.write_str("not a fact snapshot (bad magic)"),
            FactError::SchemaVersion(v) => write!(f, "fact schema version {v} is not supported"),
            FactError::Reserved => f.write_str("a reserved byte or bit is set"),
            FactError::TotalSize => f.write_str("total_size does not match the input length"),
            FactError::BadValue(what) => write!(f, "undefined value: {what}"),
            FactError::NonCanonical(what) => write!(f, "non-canonical encoding: {what}"),
            FactError::Invalid(what) => write!(f, "invalid record: {what}"),
        }
    }
}

impl std::error::Error for FactError {}

/// The snapshot header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FactHeader {
    /// The bytecode ABI of the unit (`ep9_bytecode::ABI_VERSION` when the facts were taken).
    pub bytecode_abi: u32,
    /// The unit's content hash. With the function id and slot index of a record it forms the
    /// record key.
    pub unit_hash: UnitHash,
    /// Where the facts come from.
    pub source: FactSource,
}

/// A record key inside one snapshot: the function's stable id and the slot index. The full
/// key adds the header's unit hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotKey {
    /// Stable function id (preorder, H2).
    pub function: u32,
    /// Index into the function's feedback slot kinds.
    pub slot: u32,
}

/// The fields of FACT_SCHEMA 2 that every record has, beside its [`SlotFacts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordMeta {
    /// The exit flag (H29-Q5) and the "ran" bit (MODES-D15, at the MODES-D17 sites only).
    pub flags: RecordFlags,
    /// H30-Q1: the confidence of a record of a PROFILED or HINTED snapshot, 1 (lowest) to 255
    /// (highest), or 0 if its writer gave none (a reader then uses its source's default; H32
    /// "HINTED: at lower confidence" reads it, H32-Q1). A RUNTIME record holds 0, and its
    /// encoding has no confidence byte.
    pub confidence: u8,
}

/// The slot kinds that may carry [`RecordFlags::RAN`] (MODES-D17): the sites with an
/// implicit bit.
pub const RAN_KINDS: [FeedbackSlotKind; 3] = [
    FeedbackSlotKind::BinaryOp,
    FeedbackSlotKind::CompareOp,
    FeedbackSlotKind::LoadKeyed,
];

/// The rules of a record's [`RecordMeta`] in a snapshot of `source`.
pub(crate) fn check_meta(
    source: FactSource,
    kind: FeedbackSlotKind,
    meta: RecordMeta,
) -> Result<(), FactError> {
    if meta.flags.contains(RecordFlags::RAN) && !RAN_KINDS.contains(&kind) {
        return Err(FactError::Invalid(
            "ran is only at BinaryOp, CompareOp and LoadKeyed sites",
        ));
    }
    if source == FactSource::Runtime && meta.confidence != 0 {
        return Err(FactError::Invalid("a runtime record has no confidence"));
    }
    Ok(())
}

/// The facts of one unit. Every value is canonical: records are sorted by key and checked,
/// so equal facts encode to equal bytes whatever order they were added in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FactSnapshot {
    header: FactHeader,
    records: BTreeMap<SlotKey, (SlotFacts, RecordMeta)>,
}

/// Why the validator dropped a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// The unit has no function with this id.
    NoFunction,
    /// The function has no slot with this index.
    NoSlot,
    /// The record's kind is not the slot's kind in the unit.
    KindMismatch {
        /// The slot's kind in the unit.
        unit: FeedbackSlotKind,
        /// The record's kind.
        record: FeedbackSlotKind,
    },
    /// A function reference into this unit names a function it does not have.
    NoTarget,
    /// The record gives the length of an array or a string to a load of another name.
    NotLength,
}

/// A record the validator dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dropped {
    /// The record's key.
    pub key: SlotKey,
    /// Why.
    pub reason: DropReason,
}

/// Why the validator refused a whole snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stale {
    /// The snapshot was taken under another bytecode ABI.
    BytecodeAbi {
        /// The snapshot's ABI.
        snapshot: u32,
        /// This build's ABI.
        current: u32,
    },
    /// The snapshot is about another unit (or another version of this source).
    UnitHash,
}

impl FactSnapshot {
    /// An empty snapshot.
    pub fn new(header: FactHeader) -> FactSnapshot {
        FactSnapshot {
            header,
            records: BTreeMap::new(),
        }
    }

    /// The header.
    pub fn header(&self) -> &FactHeader {
        &self.header
    }

    /// Adds (or replaces) the record of slot `slot` of function `function`, with no flag and
    /// no confidence ([`RecordMeta::default`]). The facts are put in canonical order first
    /// ([`SlotFacts::normalize`]); a record that breaks a format rule is refused and the
    /// snapshot does not change.
    pub fn insert(&mut self, function: u32, slot: u32, facts: SlotFacts) -> Result<(), FactError> {
        self.insert_with(function, slot, facts, RecordMeta::default())
    }

    /// [`FactSnapshot::insert`] with the record's flags and confidence. Refused if `meta`
    /// breaks a rule: [`RecordFlags::RAN`] at a kind that is not in [`RAN_KINDS`], or a
    /// confidence in a RUNTIME snapshot.
    pub fn insert_with(
        &mut self,
        function: u32,
        slot: u32,
        mut facts: SlotFacts,
        meta: RecordMeta,
    ) -> Result<(), FactError> {
        facts.normalize()?;
        check_meta(self.header.source, facts.kind(), meta)?;
        self.records
            .insert(SlotKey { function, slot }, (facts, meta));
        Ok(())
    }

    /// [`FactSnapshot::insert_with`] for many records that share their shapes: each shape is checked once.
    pub fn insert_shared(
        &mut self,
        function: u32,
        slot: u32,
        mut facts: SlotFacts,
        meta: RecordMeta,
        seen: &mut CheckedShapes,
    ) -> Result<(), FactError> {
        facts.normalize_shared(seen)?;
        check_meta(self.header.source, facts.kind(), meta)?;
        self.records
            .insert(SlotKey { function, slot }, (facts, meta));
        Ok(())
    }

    /// The record of a slot.
    pub fn get(&self, function: u32, slot: u32) -> Option<&SlotFacts> {
        self.records.get(&SlotKey { function, slot }).map(|r| &r.0)
    }

    /// The flags and confidence of the record of a slot.
    pub fn meta(&self, function: u32, slot: u32) -> Option<RecordMeta> {
        self.records.get(&SlotKey { function, slot }).map(|r| r.1)
    }

    /// Removes the record of a slot.
    pub fn remove(&mut self, function: u32, slot: u32) -> Option<SlotFacts> {
        self.records
            .remove(&SlotKey { function, slot })
            .map(|r| r.0)
    }

    /// The records in key order.
    pub fn records(&self) -> impl Iterator<Item = (SlotKey, &SlotFacts)> {
        self.records.iter().map(|(k, v)| (*k, &v.0))
    }

    /// The records in key order, each with its flags and confidence.
    pub fn records_with_meta(&self) -> impl Iterator<Item = (SlotKey, &SlotFacts, RecordMeta)> {
        self.records.iter().map(|(k, v)| (*k, &v.0, v.1))
    }

    /// The number of records.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// True if there are no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// A record from the decoder, which checks the order of keys itself.
    pub(crate) fn push_decoded(&mut self, key: SlotKey, facts: SlotFacts, meta: RecordMeta) {
        self.records.insert(key, (facts, meta));
    }

    /// The records, to change in place (the decoder's second pass after an open value folded
    /// two shapes into one, `codec.rs`).
    pub(crate) fn records_mut(&mut self) -> impl Iterator<Item = &mut SlotFacts> {
        self.records.values_mut().map(|r| &mut r.0)
    }

    /// Checks the snapshot against `unit`, the unit it claims to describe.
    ///
    /// - The whole snapshot is refused ([`Stale`]) if its bytecode ABI is not this build's,
    ///   or its unit hash is not `unit`'s content hash.
    /// - A record is dropped, never trusted, if its function or slot does not exist, if its
    ///   kind is not `unit.functions[f].feedback_slots[i]`, if it names a function of this
    ///   unit that does not exist, or if it says `length` at a load of another name. The check of
    ///   such a load is the kind of the object only, so no run would see the mistake.
    ///
    /// Computing the content hash serializes the unit once.
    pub fn validate(mut self, unit: &CompiledUnit) -> Result<(FactSnapshot, Vec<Dropped>), Stale> {
        if self.header.bytecode_abi != ABI_VERSION {
            return Err(Stale::BytecodeAbi {
                snapshot: self.header.bytecode_abi,
                current: ABI_VERSION,
            });
        }
        if self.header.unit_hash != unit.content_hash() {
            return Err(Stale::UnitHash);
        }
        let mut dropped = Vec::new();
        let unit_hash = self.header.unit_hash;
        // Of the function of the last record that says `length`: the records have the order of the functions.
        let mut lengths: Option<(u32, BTreeSet<u32>)> = None;
        self.records.retain(|&key, (facts, _)| {
            let reason = match unit.functions.get(key.function as usize) {
                None => Some(DropReason::NoFunction),
                Some(f) => match f.feedback_slots.get(key.slot as usize) {
                    None => Some(DropReason::NoSlot),
                    Some(&k) if k != facts.kind() => Some(DropReason::KindMismatch {
                        unit: k,
                        record: facts.kind(),
                    }),
                    Some(_) => {
                        let mut bad = false;
                        facts.for_each_function(&mut |r| {
                            if let FunctionRef::Js { unit: u, function } = r
                                && *u == unit_hash
                                && *function as usize >= unit.functions.len()
                            {
                                bad = true;
                            }
                        });
                        if bad {
                            Some(DropReason::NoTarget)
                        } else if says_length(facts) {
                            if lengths.as_ref().is_none_or(|l| l.0 != key.function) {
                                lengths = Some((key.function, length_slots(unit, f)));
                            }
                            let fits = lengths.as_ref().is_some_and(|l| l.1.contains(&key.slot));
                            (!fits).then_some(DropReason::NotLength)
                        } else {
                            None
                        }
                    }
                },
            };
            match reason {
                Some(reason) => {
                    dropped.push(Dropped { key, reason });
                    false
                }
                None => true,
            }
        });
        Ok((self, dropped))
    }
}

/// A case of the record is the length of an array or a string.
fn says_length(facts: &SlotFacts) -> bool {
    let SlotFacts::LoadNamed(p) = facts else {
        return false;
    };
    let length = |a: &Access| matches!(a, Access::ArrayLength | Access::StringLength);
    p.cases.iter().any(|c| length(&c.access))
}

/// The slots of the loads `o.length` in `f`.
fn length_slots(unit: &CompiledUnit, f: &Function) -> BTreeSet<u32> {
    let is_length = |constant: u32| match f.constants.get(constant as usize) {
        Some(&Constant::String(id)) => unit
            .string(id)
            .to_utf16()
            .iter()
            .copied()
            .eq("length".encode_utf16()),
        _ => false,
    };
    Instructions::new(&f.bytecode)
        .map_while(Result::ok)
        .filter(|i| {
            matches!(
                i.opcode,
                Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar
            )
        })
        .filter(|i| is_length(i.unsigned(1)))
        .map(|i| i.unsigned(2))
        .collect()
}
