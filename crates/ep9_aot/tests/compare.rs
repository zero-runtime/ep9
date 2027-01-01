//! The verdicts of `compare.rs`.

use ep9_aot::compare::{Verdict, compare, counts};
use ep9_bytecode::ABI_VERSION;
use ep9_facts::{
    BinaryHint, CallFacts, CompareHint, ElementsKind, ElementsKindSet, FactHeader, FactSnapshot,
    FactSource, FunctionRef, IcState, KeySet, KeyedFacts, KeyedHint, SlotFacts, TargetFacts,
    TypeSet,
};

fn one(unit: u8, facts: Option<SlotFacts>) -> FactSnapshot {
    let mut s = FactSnapshot::new(FactHeader {
        bytecode_abi: ABI_VERSION,
        unit_hash: [unit; 32],
        source: FactSource::Runtime,
    });
    if let Some(f) = facts {
        assert_eq!(s.insert(0, 0, f), Ok(()));
    }
    s
}

/// `said` by the step beside `seen` by the run, whose unit has another hash (rule J3).
fn verdict(said: Option<SlotFacts>, seen: SlotFacts) -> Option<Verdict> {
    let places = compare(&one(1, said), &one(2, Some(seen)));
    places.first().map(|p| p.verdict)
}

#[test]
fn an_operator_is_right_wide_wrong_or_missing() {
    let op = SlotFacts::BinaryOp;
    let int = op(BinaryHint::INT32);
    let number = op(BinaryHint::INT32 | BinaryHint::NUMBER);
    let string = op(BinaryHint::INT32 | BinaryHint::STRING);
    assert_eq!(
        verdict(Some(int.clone()), int.clone()),
        Some(Verdict::Right)
    );
    assert_eq!(
        verdict(Some(number.clone()), int.clone()),
        Some(Verdict::Wide)
    );
    assert_eq!(
        verdict(Some(int.clone()), number.clone()),
        Some(Verdict::Wrong)
    );
    // The site runs the generic step, which is right for numbers too.
    assert_eq!(verdict(Some(string), number), Some(Verdict::Wide));
    assert_eq!(verdict(None, int), Some(Verdict::Missing));
    let less = SlotFacts::CompareOp;
    let number = less(CompareHint::INT32 | CompareHint::NUMBER);
    assert_eq!(
        verdict(Some(number), less(CompareHint::INT32)),
        Some(Verdict::Wide)
    );
}

#[test]
fn a_call_counts_by_the_number_of_the_function() {
    let call = |unit: u8, function: u32, state: IcState| {
        SlotFacts::Call(CallFacts {
            count: 1,
            callees: TargetFacts {
                state,
                targets: match state {
                    IcState::Monomorphic => vec![FunctionRef::Js {
                        unit: [unit; 32],
                        function,
                    }],
                    _ => Vec::new(),
                },
            },
            result: TypeSet::EMPTY,
        })
    };
    let mono = IcState::Monomorphic;
    assert_eq!(
        verdict(Some(call(1, 7, mono)), call(2, 7, mono)),
        Some(Verdict::Right)
    );
    assert_eq!(
        verdict(Some(call(1, 7, mono)), call(2, 8, mono)),
        Some(Verdict::Wrong)
    );
    // Too many targets for a list: nothing to say is right.
    let many = call(2, 0, IcState::Megamorphic);
    assert_eq!(verdict(None, many.clone()), Some(Verdict::Right));
    assert_eq!(verdict(Some(call(1, 7, mono)), many), Some(Verdict::Wrong));
    // A call that never ran does not count.
    assert_eq!(verdict(None, call(2, 0, IcState::Uninitialized)), None);
}

#[test]
fn an_element_counts_by_the_form_of_the_cells() {
    let keyed = |kind: ElementsKind, hint: KeyedHint| {
        SlotFacts::LoadKeyed(KeyedFacts {
            keys: KeySet::INDEX,
            hint,
            kinds: ElementsKindSet::of(kind),
            ..KeyedFacts::default()
        })
    };
    let ints = keyed(ElementsKind::PackedInt32, KeyedHint::ARRAY);
    let any = keyed(ElementsKind::HoleyElements, KeyedHint::ARRAY);
    let doubles = keyed(ElementsKind::PackedDouble, KeyedHint::ARRAY);
    let past = keyed(
        ElementsKind::PackedInt32,
        KeyedHint::ARRAY | KeyedHint::OUT_OF_BOUNDS,
    );
    assert_eq!(verdict(Some(ints.clone()), any), Some(Verdict::Right));
    assert_eq!(verdict(Some(ints.clone()), doubles), Some(Verdict::Wrong));
    assert_eq!(
        verdict(Some(past.clone()), ints.clone()),
        Some(Verdict::Wide)
    );
    assert_eq!(verdict(Some(ints), past), Some(Verdict::Wrong));
}

#[test]
fn the_counts_go_by_kind() {
    let int = SlotFacts::BinaryOp(BinaryHint::INT32);
    let places = compare(&one(1, None), &one(2, Some(int)));
    assert_eq!(
        counts(&places).into_iter().collect::<Vec<_>>(),
        [("operator", [0, 0, 0, 1])]
    );
}
