//! The merge of a training run and the link step (`merge.rs`, rules M1 to M5).

use ep9_aot::merge::{MAYBE, Merge, PROFILED, merge};
use ep9_bytecode::ABI_VERSION;
use ep9_facts::{
    BinaryHint, CallFacts, ElementsKind, ElementsKindSet, FactHeader, FactSnapshot, FactSource,
    FunctionRef, IcState, KeySet, KeyedFacts, KeyedHint, RecordFlags, RecordMeta, SlotFacts,
    TargetFacts, TypeSet,
};

type Rows<'a> = &'a [(u32, SlotFacts, RecordFlags)];

fn facts(source: FactSource, rows: Rows<'_>) -> FactSnapshot {
    let mut s = FactSnapshot::new(FactHeader {
        bytecode_abi: ABI_VERSION,
        unit_hash: [1; 32],
        source,
    });
    for (slot, facts, flags) in rows {
        let meta = RecordMeta {
            flags: *flags,
            confidence: 120,
        };
        assert_eq!(s.insert_with(0, *slot, facts.clone(), meta), Ok(()));
    }
    s
}

fn call(state: IcState, targets: &[u16], result: TypeSet) -> SlotFacts {
    SlotFacts::Call(CallFacts {
        count: 1,
        callees: TargetFacts {
            state,
            targets: targets.iter().map(|&b| FunctionRef::Builtin(b)).collect(),
        },
        result,
    })
}

const NONE: RecordFlags = RecordFlags::EMPTY;

fn both(profile: Rows<'_>, link: Rows<'_>, ran: bool) -> Option<FactSnapshot> {
    let (p, l) = (
        facts(FactSource::Profiled, profile),
        facts(FactSource::Hinted, link),
    );
    merge(&Merge {
        profile: Some(&p),
        link: Some(&l),
        hints: None,
        ran,
    })
}

#[test]
fn a_run_wins_and_the_link_step_fills_the_rest() {
    let int = SlotFacts::BinaryOp(BinaryHint::INT32);
    let num = SlotFacts::BinaryOp(BinaryHint::INT32 | BinaryHint::NUMBER);
    let ran = RecordFlags::RAN;
    let m = both(
        &[(0, num.clone(), ran), (1, int.clone(), NONE)],
        &[
            (0, int.clone(), NONE),
            (1, num.clone(), NONE),
            (2, int.clone(), NONE),
        ],
        true,
    )
    .unwrap();
    assert_eq!(m.get(0, 0), Some(&num));
    assert_eq!(m.meta(0, 0).unwrap().confidence, PROFILED);
    // Slot 1 never ran, and slot 2 has no record of the run.
    assert_eq!(m.get(0, 1), Some(&num));
    assert_eq!(m.get(0, 2), Some(&int));
    assert_eq!(m.meta(0, 2).unwrap().confidence, 120);
}

#[test]
fn an_int32_that_may_say_never_ran_wins_over_other_numbers_only() {
    let int = SlotFacts::BinaryOp(BinaryHint::INT32);
    let num = SlotFacts::BinaryOp(BinaryHint::INT32 | BinaryHint::NUMBER);
    let text = SlotFacts::BinaryOp(BinaryHint::INT32 | BinaryHint::STRING);
    let load = |kinds: &[ElementsKind]| {
        SlotFacts::LoadKeyed(KeyedFacts {
            keys: KeySet::INDEX,
            hint: KeyedHint::ARRAY,
            kinds: kinds
                .iter()
                .fold(ElementsKindSet::EMPTY, |a, &k| a | ElementsKindSet::of(k)),
            ..KeyedFacts::default()
        })
    };
    let (ints, doubles) = (ElementsKind::PackedInt32, ElementsKind::PackedDouble);
    let run = [
        (0, int.clone(), NONE),
        (1, int.clone(), NONE),
        (2, int.clone(), NONE),
        (3, load(&[]), NONE),
        (4, load(&[]), NONE),
    ];
    let link = [
        (0, num, NONE),
        (2, text.clone(), NONE),
        (3, load(&[ints, doubles]), NONE),
        (4, load(&[doubles]), NONE),
    ];
    let m = both(&run, &link, false).unwrap();
    assert_eq!(m.get(0, 0), Some(&int));
    assert_eq!(m.meta(0, 0).unwrap().confidence, MAYBE);
    assert_eq!(m.get(0, 1), Some(&int));
    // The line with the string and the one with the doubles did not run.
    assert_eq!(m.get(0, 2), Some(&text));
    assert_eq!(m.get(0, 3), Some(&load(&[])));
    assert_eq!(m.get(0, 4), Some(&load(&[doubles])));
    // A T0 with the flag says that slot 0 never ran.
    let m = both(&run, &link, true).unwrap();
    assert_eq!(m.get(0, 0), Some(&link[0].1));
}

#[test]
fn a_site_that_a_run_saw_wide_stays_wide() {
    let wide = call(IcState::Megamorphic, &[], TypeSet::EMPTY);
    let one = call(IcState::Monomorphic, &[3], TypeSet::INT32);
    let m = both(&[(0, wide, NONE)], &[(0, one.clone(), NONE)], true).unwrap();
    let Some(SlotFacts::Call(c)) = m.get(0, 0) else {
        panic!("no call");
    };
    assert_eq!(
        (c.callees.state, c.callees.targets.len()),
        (IcState::Megamorphic, 0)
    );
    // A site that failed at run time keeps its flag and gets nothing from the link step.
    let int = SlotFacts::BinaryOp(BinaryHint::OTHER);
    let m = both(
        &[(0, int.clone(), RecordFlags::EXITED)],
        &[(0, SlotFacts::BinaryOp(BinaryHint::INT32), NONE)],
        true,
    )
    .unwrap();
    assert_eq!(m.get(0, 0), Some(&int));
    assert!(m.meta(0, 0).unwrap().flags.contains(RecordFlags::EXITED));
}

#[test]
fn the_kind_of_a_result_comes_from_the_link_step() {
    let ran = call(IcState::Monomorphic, &[3], TypeSet::EMPTY);
    let said = call(IcState::Monomorphic, &[3], TypeSet::DOUBLE);
    let m = both(&[(0, ran, NONE)], &[(0, said.clone(), NONE)], true).unwrap();
    assert_eq!(m.get(0, 0), Some(&said));
}

#[test]
fn one_source_alone_is_enough_and_none_gives_nothing() {
    let int = SlotFacts::BinaryOp(BinaryHint::INT32);
    let l = facts(FactSource::Hinted, &[(4, int.clone(), NONE)]);
    let m = merge(&Merge {
        link: Some(&l),
        ..Merge::default()
    })
    .unwrap();
    assert_eq!((m.len(), m.header().source), (1, FactSource::Hinted));
    assert_eq!(m.get(0, 4), Some(&int));
    assert_eq!(merge(&Merge::default()), None);
}
