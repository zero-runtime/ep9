//! Compares the facts of the step with those of a run of the same program: right, wide, wrong or missing.
//!
//! | Verdict | The step against the run |
//! |---|---|
//! | [`Verdict::Right`] | says the same |
//! | [`Verdict::Wide`] | allows what the run saw and more: the code is right for it, but slower |
//! | [`Verdict::Wrong`] | does not allow what the run saw: the code leaves at a check |
//! | [`Verdict::Missing`] | says nothing |
//!
//! | # | Rule |
//! |---|---|
//! | J1 | A place where the run saw nothing does not count. T0 writes `int32` for an operator that never ran, so such a place counts as one that saw int32 |
//! | J3 | A function of the unit itself counts by its number: the header of the unit that ran may name another build of the engine, and then its hash is another one |
//! | J2 | A shape counts by the place of the field (index and room), as `ep9_opt` reads it |

use std::collections::BTreeMap;

use ep9_facts::{
    Access, BinaryHint, CompareHint, ElementsKind, FactSnapshot, FunctionRef, IcState, KeySet,
    KeyedFacts, KeyedHint, PropertyFacts, SlotFacts, SlotKey, TargetFacts, UnitHash, ViewSet,
};

/// See the module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// The same.
    Right,
    /// More than the run saw.
    Wide,
    /// Not what the run saw.
    Wrong,
    /// Nothing.
    Missing,
}

/// One place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The function and the slot.
    pub key: SlotKey,
    /// The kind of the slot.
    pub kind: &'static str,
    /// The result.
    pub verdict: Verdict,
}

/// Each place where `run` saw something, with what `link` says of it.
#[must_use]
pub fn compare(link: &FactSnapshot, run: &FactSnapshot) -> Vec<Place> {
    let mut out = Vec::new();
    for (key, seen) in run.records() {
        let said = link.get(key.function, key.slot);
        let own = [link.header().unit_hash, run.header().unit_hash];
        if let Some((kind, verdict)) = place(said, seen, own) {
            out.push(Place { key, kind, verdict });
        }
    }
    out
}

/// The counts of `places` by kind: right, wide, wrong, missing.
#[must_use]
pub fn counts(places: &[Place]) -> BTreeMap<&'static str, [u32; 4]> {
    let mut out: BTreeMap<&'static str, [u32; 4]> = BTreeMap::new();
    for p in places {
        out.entry(p.kind).or_default()[p.verdict as usize] += 1;
    }
    out
}

fn place(
    said: Option<&SlotFacts>,
    seen: &SlotFacts,
    own: [UnitHash; 2],
) -> Option<(&'static str, Verdict)> {
    use SlotFacts as S;
    Some(match (seen, said) {
        (S::LoadNamed(r), l) => {
            let l = match l {
                Some(S::LoadNamed(l)) => Some(l),
                _ => None,
            };
            (
                if own_member(r) {
                    "load built-in"
                } else {
                    "load field"
                },
                property(l, r)?,
            )
        }
        (S::StoreNamed(r), l) => {
            let l = match l {
                Some(S::StoreNamed(l)) => Some(l),
                _ => None,
            };
            ("store field", property(l, r)?)
        }
        (S::DefineNamedOwn(r), l) => {
            let l = match l {
                Some(S::DefineNamedOwn(l)) => Some(l),
                _ => None,
            };
            ("store field", property(l, r)?)
        }
        (S::BinaryOp(r), l) => {
            let l = match l {
                Some(S::BinaryOp(l)) => Some(binary(*l)),
                _ => None,
            };
            ("operator", ordered(l, binary(*r)))
        }
        (S::CompareOp(r), l) => {
            let l = match l {
                Some(S::CompareOp(l)) => Some(less(*l)),
                _ => None,
            };
            ("compare", ordered(l, less(*r)))
        }
        (S::Call(r), l) => {
            let l = match l {
                Some(S::Call(l)) => Some(&l.callees),
                _ => None,
            };
            ("call", targets(l, &r.callees, own)?)
        }
        (S::LoadKeyed(r), l) => {
            let l = match l {
                Some(S::LoadKeyed(l)) => Some(l),
                _ => None,
            };
            ("load element", keyed(l, r)?)
        }
        (S::StoreKeyed(r), l) => {
            let l = match l {
                Some(S::StoreKeyed(l)) => Some(l),
                _ => None,
            };
            ("store element", keyed(l, r)?)
        }
        (S::Literal(r), l) => {
            let r = r.elements?;
            let l = match l {
                Some(S::Literal(l)) => l.elements,
                _ => None,
            };
            (
                "array literal",
                match l {
                    None => Verdict::Missing,
                    Some(l) if l == r => Verdict::Right,
                    Some(l) if l > r && l as u8 % 2 >= r as u8 % 2 => Verdict::Wide,
                    Some(_) => Verdict::Wrong,
                },
            )
        }
        _ => return None,
    })
}

/// Each case ends in a prototype or a getter of the engine (`list.push`, `text.length`), which `ep9_opt`
/// makes nothing of: the call behind it has the target.
fn own_member(p: &PropertyFacts) -> bool {
    let engine = |c: &ep9_facts::PropertyCase| {
        matches!(c.receiver.proto, ep9_facts::ProtoRef::Intrinsic(1..))
            && !matches!(c.access, Access::ArrayLength)
            || matches!(
                c.access,
                Access::Getter {
                    getter: FunctionRef::Builtin(_),
                    ..
                }
            )
    };
    !p.cases.is_empty() && p.cases.iter().all(engine)
}

/// What a case tells of the place of the field (rule J2).
fn spots(p: &PropertyFacts) -> Vec<(u8, u16, u16)> {
    let mut out: Vec<_> = p
        .cases
        .iter()
        .map(|c| match &c.access {
            Access::OwnField { field } => (0, *field, c.receiver.capacity),
            Access::AddField { field, to } => (1, *field, to.capacity),
            Access::ProtoField { depth, field, .. } => (2, *field, u16::from(*depth)),
            Access::ArrayLength => (3, 0, 0),
            Access::Getter { depth, .. } => (4, 0, u16::from(*depth)),
            Access::Setter { depth, .. } => (5, 0, u16::from(*depth)),
            Access::StringLength => (6, 0, 0),
            Access::Missing { depth } => (7, 0, u16::from(*depth)),
            _ => (9, 0, 0),
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn property(said: Option<&PropertyFacts>, seen: &PropertyFacts) -> Option<Verdict> {
    let r = spots(seen);
    match seen.state {
        IcState::Uninitialized => return None,
        IcState::Megamorphic => {
            return Some(match said {
                None => Verdict::Right,
                Some(_) => Verdict::Wrong,
            });
        }
        _ => {}
    }
    if r.is_empty() || r.iter().any(|s| s.0 == 9) {
        // A generic access, or a receiver that has no name: a reader makes nothing of it.
        return None;
    }
    let Some(said) = said else {
        return Some(Verdict::Missing);
    };
    Some(contains(&spots(said), &r))
}

fn contains<T: PartialEq>(said: &[T], seen: &[T]) -> Verdict {
    if said == seen {
        Verdict::Right
    } else if seen.iter().all(|s| said.contains(s)) {
        Verdict::Wide
    } else {
        Verdict::Wrong
    }
}

/// int32, number, or the set of the other kinds.
fn binary(h: BinaryHint) -> u16 {
    let rest =
        h.bits() & !(BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW | BinaryHint::NUMBER).bits();
    if rest != 0 {
        return 0x100 | u16::from(rest);
    }
    u16::from(h.bits() != BinaryHint::INT32.bits() && !h.is_empty())
}

fn less(h: CompareHint) -> u16 {
    let string = CompareHint::ATOM | CompareHint::STRING;
    let rest = h.bits() & !(CompareHint::INT32 | CompareHint::NUMBER | string).bits();
    let text = if h.bits() & string.bits() == 0 {
        0
    } else {
        0x1000
    };
    if rest | text != 0 {
        return 0x2000 | rest | text;
    }
    u16::from(h.contains(CompareHint::NUMBER))
}

/// Kinds from [`binary`] and [`less`]: number allows int32, and a larger set allows a smaller one.
/// `ep9_opt` runs the generic step for every set with another kind than numbers, so such a set is right for
/// each value and never wrong.
fn ordered(said: Option<u16>, seen: u16) -> Verdict {
    match said {
        None => Verdict::Missing,
        Some(l) if l == seen => Verdict::Right,
        Some(1) if seen == 0 => Verdict::Wide,
        Some(l) if l > 1 && (seen <= 1 || l & seen == seen) => Verdict::Wide,
        Some(_) => Verdict::Wrong,
    }
}

fn targets(said: Option<&TargetFacts>, seen: &TargetFacts, own: [UnitHash; 2]) -> Option<Verdict> {
    // Rule J3.
    let list = |t: &TargetFacts, own: UnitHash| -> Vec<FunctionRef> {
        let one = |r: &FunctionRef| match *r {
            FunctionRef::Js { unit, function } if unit == own => FunctionRef::Js {
                unit: [0; 32],
                function,
            },
            r => r,
        };
        let mut out: Vec<_> = t.targets.iter().map(one).collect();
        out.sort_unstable();
        out
    };
    match seen.state {
        IcState::Uninitialized => None,
        IcState::Megamorphic => Some(match said {
            None => Verdict::Right,
            Some(l) if l.state == IcState::Monomorphic => Verdict::Wrong,
            Some(_) => Verdict::Right,
        }),
        _ if seen.targets.is_empty() => None,
        _ => Some(said.map_or(Verdict::Missing, |l| {
            contains(&list(l, own[0]), &list(seen, own[1]))
        })),
    }
}

fn keyed(said: Option<&KeyedFacts>, seen: &KeyedFacts) -> Option<Verdict> {
    // A load of an int32 from an array has no bit of its own: a site that never ran looks the same.
    if seen.kinds.is_empty() && (seen.hint.is_empty() || seen.hint == KeyedHint::ARRAY) {
        return None;
    }
    let Some(said) = said else {
        return Some(Verdict::Missing);
    };
    let (l, r) = (forms(said), forms(seen));
    if l == ["generic"] && l != r {
        // The step says that the site needs the generic way: right for each value, but slower.
        return Some(Verdict::Wide);
    }
    Some(contains(&l, &r))
}

/// The forms of the cells, as `ep9_opt` reads them (`build/elem.rs`, `build/view.rs`): values, doubles, the one
/// type of typed arrays, or a site that is generic.
fn forms(k: &KeyedFacts) -> Vec<&'static str> {
    let both = KeyedHint::ARRAY | KeyedHint::OBJECT;
    let no_array = k.hint | KeyedHint::ARRAY == both && k.kinds.is_empty();
    if no_array && k.keys == KeySet::INDEX && k.views != ViewSet::MANY {
        let one = ViewSet::BITS.iter().find(|(ty, _)| k.views == *ty);
        if let Some((_, name)) = one {
            return vec![name];
        }
    }
    if k.hint != KeyedHint::ARRAY || k.keys != KeySet::INDEX {
        return vec!["generic"];
    }
    let double =
        |k: ElementsKind| matches!(k, ElementsKind::PackedDouble | ElementsKind::HoleyDouble);
    let mut out = Vec::new();
    if k.kinds.kinds().any(|k| !double(k)) {
        out.push("values");
    }
    if k.kinds.kinds().any(double) {
        out.push("doubles");
    }
    out
}
