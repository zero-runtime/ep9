//! I3 (H38 D4, R9 first half): the site table builder and reader, v0 bytes.

use ep9_baseline::sites::{
    SiteError, SiteTable, SiteTableBuilder, TAG_POSITIONS, TAG_STACK_MAPS, VERSION,
};

/// Sites of one function: (pc offset, bytecode offset). The loop body at offset 7 has 2 pcs.
const SITES: [(u32, u32); 6] = [
    (0, 0),
    (16, 3),
    (40, 7),
    (44, 7),
    (96, 2),
    (300_000, 70_000),
];

fn table() -> Vec<u8> {
    let mut b = SiteTableBuilder::new();
    for (pc, off) in SITES {
        b.push(pc, off).unwrap();
    }
    b.finish()
}

#[test]
fn round_trip() {
    let bytes = table();
    assert_eq!(bytes[0], VERSION);
    assert_eq!(bytes[1], TAG_POSITIONS);
    let t = SiteTable::parse(&bytes).unwrap();
    assert_eq!(t.iter().collect::<Vec<_>>(), SITES);
    assert_eq!(t.len(), SITES.len());
    let empty = SiteTableBuilder::new().finish();
    assert_eq!(empty, [VERSION]);
    assert!(SiteTable::parse(&empty).unwrap().is_empty());
}

#[test]
fn both_lookups() {
    let t = SiteTable::parse(&table()).unwrap();
    // offset -> pc: the lowest pc (a loop entry or a handler entry, note (10)).
    assert_eq!(t.pc_of(7), Some(40));
    assert_eq!(t.pc_of(2), Some(96));
    assert_eq!(t.pc_of(70_000), Some(300_000));
    assert_eq!(t.pc_of(5), None);
    // pc -> offset: the last site at or before the pc.
    assert_eq!(t.offset_of(0), Some(0));
    assert_eq!(t.offset_of(15), Some(0));
    assert_eq!(t.offset_of(16), Some(3));
    assert_eq!(t.offset_of(43), Some(7));
    assert_eq!(t.offset_of(95), Some(7));
    assert_eq!(t.offset_of(u32::MAX), Some(70_000));
    let late = {
        let mut b = SiteTableBuilder::new();
        b.push(8, 1).unwrap();
        SiteTable::parse(&b.finish()).unwrap()
    };
    assert_eq!(late.offset_of(7), None, "a pc before the first site");
}

/// The table holds no absolute address (note (11)): one function at 2 code addresses gives
/// the same bytes, because each pc is an offset from the code start.
#[test]
fn the_same_function_at_two_code_addresses_gives_equal_bytes() {
    let at = |base: usize| {
        let mut b = SiteTableBuilder::new();
        for (pc, off) in SITES {
            let abs = base + pc as usize;
            b.push((abs - base) as u32, off).unwrap();
        }
        b.finish()
    };
    assert_eq!(at(0x7f00_0000_1000), at(0x7f00_0420_2000));
}

/// R9 (first half): CodeDesc stack maps are empty in v1, so a stack-map section is refused.
#[test]
fn a_stack_map_section_is_refused() {
    let mut bytes = table();
    bytes.extend_from_slice(&[TAG_STACK_MAPS, 1, 0]);
    assert_eq!(SiteTable::parse(&bytes), Err(SiteError::StackMaps));
    assert_eq!(
        SiteTable::parse(&[VERSION, TAG_STACK_MAPS, 0]),
        Err(SiteError::StackMaps)
    );
}

#[test]
fn each_bad_table_has_its_own_error() {
    assert_eq!(SiteTable::parse(&[]), Err(SiteError::Truncated));
    assert_eq!(SiteTable::parse(&[1]), Err(SiteError::Version(1)));
    assert_eq!(
        SiteTable::parse(&[VERSION, 9, 0]),
        Err(SiteError::UnknownTag(9))
    );
    let bytes = table();
    for cut in 2..bytes.len() {
        let r = SiteTable::parse(&bytes[..cut]);
        assert!(
            matches!(r, Err(SiteError::Truncated)),
            "cut at {cut}: {r:?}"
        );
    }
    let mut twice = table();
    twice.extend_from_slice(&table()[1..]);
    assert_eq!(
        SiteTable::parse(&twice),
        Err(SiteError::Duplicate(TAG_POSITIONS))
    );
    // count 1, one pair (0, 0), then 1 stray byte inside the section.
    assert_eq!(
        SiteTable::parse(&[VERSION, TAG_POSITIONS, 4, 1, 0, 0, 0]),
        Err(SiteError::Trailing)
    );
    // 2 pairs with a pc delta of 0 for the second: not rising.
    assert_eq!(
        SiteTable::parse(&[VERSION, TAG_POSITIONS, 5, 2, 4, 0, 0, 1]),
        Err(SiteError::PcNotRising)
    );
    // A bytecode offset below 0.
    assert_eq!(
        SiteTable::parse(&[VERSION, TAG_POSITIONS, 3, 1, 0, 0x7f]),
        Err(SiteError::Range)
    );
    let mut b = SiteTableBuilder::new();
    b.push(10, 0).unwrap();
    assert_eq!(b.push(10, 1), Err(SiteError::PcNotRising));
    assert_eq!(b.push(9, 1), Err(SiteError::PcNotRising));
}
