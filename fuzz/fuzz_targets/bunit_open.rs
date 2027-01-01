//! The bytecode unit opener (A1, a1-design.md section 4 and a1-adr-fill.md item 8):
//! `ep9_unit::bunit::open` on fuzzed container bytes, checked against `ep9_unit::check` (H35
//! S4). Month-end fuzz only (docs/plan/10-quality.md, the monthly runs); it is not in
//! FUZZ_SMOKE.
//!
//! ```text
//! input: byte 0 = mode, then the container
//!   mode bit 0 clear: raw form, the container as it is
//!   mode bit 0 set:   fix-up form: write this host's engine build id and `codegen_flags` into the header, the id into
//!                     the CompiledUnit of the bytecode section (when the section table names
//!                     one inside the bytes and it holds a whole CompiledUnit header), the
//!                     content hash of that unit, then the container content hash (the
//!                     signature section zero, H35 S4 step 2). So a mutation reaches the
//!                     section checks, not only steps 1-3.
//! check(bytes, host) and bunit::open(bytes, host) on HostInfo::current():
//!   check LoadError          -> open is a load error
//!   check Source             -> open is source (the source section as it is) or a load error
//!   check Load or Bytecode   -> open is load (also with native code whose function table and
//!                               unwind section are good), native-n/a or bytecode (a unit that has
//!                               this build id and fits the source section and the header
//!                               flags), or a load error (the sections disagree)
//! crash = a panic or an abort anywhere, or an outcome that breaks the table above
//! ```
//!
//! The target never enables the `aot` feature of ep9_unit (the unit writer, H27), as unit_loader.
#![no_main]

use ep9_bytecode::sha256::sha256;
use ep9_bytecode::{HEADER_SIZE, compute_content_hash, header_offsets};
use ep9_unit::bunit::{self, Opened};
use ep9_unit::functions;
use ep9_unit::{
    HostInfo, MAX_SECTIONS, Outcome, SECTION_ENTRY_SIZE, SECTION_TABLE_OFFSET, SectionKind,
    UnitHeader, check, entry_offsets, offsets, unit_section,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let host = HostInfo::current();
    let mut bytes = rest.to_vec();
    if mode & 1 != 0 && bytes.len() >= SECTION_TABLE_OFFSET {
        let id = offsets::ENGINE_BUILD_ID;
        bytes[id..id + 16].copy_from_slice(&host.engine_build_id);
        let key = offsets::CODEGEN_FLAGS;
        bytes[key..key + 8].copy_from_slice(&host.codegen_flags);
        if let Some(r) = section_range(&bytes, SectionKind::Bytecode)
            && r.len() >= HEADER_SIZE
        {
            let unit = &mut bytes[r];
            let id = header_offsets::BUILD_ID;
            unit[id..id + 16].copy_from_slice(&host.engine_build_id);
            let hash = compute_content_hash(unit);
            let at = header_offsets::CONTENT_HASH;
            unit[at..at + 32].copy_from_slice(&hash);
        }
        let hash = content_hash(&bytes);
        bytes[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32].copy_from_slice(&hash);
    }
    let outcome = check(&bytes, &host);
    let opened = bunit::open(&bytes, &host);
    let name = opened.outcome_name();
    match outcome {
        Outcome::LoadError => assert_eq!(name, "load-error", "check gives a load error"),
        Outcome::Source => {
            if let Opened::Source { source, flags, .. } = &opened {
                let section = unit_section(&bytes, SectionKind::Source);
                assert_eq!(section, Some(source.as_bytes()), "not the source section");
                let header = UnitHeader::decode(&bytes).expect("a header that check read");
                assert_eq!(*flags, header.source_flags, "not the header flags");
            } else {
                assert_eq!(name, "load-error", "check gives source");
            }
        }
        Outcome::Load | Outcome::Bytecode => {
            if let Some(unit) = opened.unit() {
                let source = unit_section(&bytes, SectionKind::Source).expect("a source");
                let source = std::str::from_utf8(source).expect("a UTF-8 source section");
                let header = UnitHeader::decode(&bytes).expect("a header that check read");
                assert_eq!(unit.header.engine_build_id, host.engine_build_id);
                assert_eq!(
                    unit.source.as_deref(),
                    Some(source),
                    "not the source section"
                );
                assert!(
                    bunit::fits_text(unit, source, header.source_flags),
                    "a unit of another text or flags"
                );
                // Native code loads if the verdict is Load and its table and unwind data are there.
                let text = unit_section(&bytes, SectionKind::Text);
                let native = text.is_some_and(|text| {
                    unit_section(&bytes, SectionKind::Unwind).is_some()
                        && unit_section(&bytes, SectionKind::Rodata)
                            .is_some_and(|table| functions::decode(table, text.len()).is_ok())
                });
                let want = match (text.is_some(), outcome) {
                    (true, Outcome::Load) if native => "load",
                    (true, _) => "bytecode",
                    (false, Outcome::Load) => "load",
                    (false, _) => "native-n/a",
                };
                assert_eq!(name, want, "the outcome of a unit that opens");
            } else {
                assert_eq!(name, "load-error", "check gives {outcome:?}");
            }
        }
    }
});

/// The range of the first table entry of `kind` when it lies inside `bytes` (no other check).
fn section_range(bytes: &[u8], kind: SectionKind) -> Option<std::ops::Range<usize>> {
    let count = u32::from_le_bytes(
        bytes
            .get(offsets::SECTION_COUNT..offsets::SECTION_COUNT + 4)?
            .try_into()
            .ok()?,
    )
    .min(MAX_SECTIONS) as usize;
    (0..count).find_map(|i| {
        let at = SECTION_TABLE_OFFSET + i * SECTION_ENTRY_SIZE;
        let e = bytes.get(at..at + SECTION_ENTRY_SIZE)?;
        let u64_at = |o: usize| u64::from_le_bytes(e[o..o + 8].try_into().unwrap());
        if u32::from_le_bytes(e[..4].try_into().unwrap()) != kind as u32 {
            return None;
        }
        let start = usize::try_from(u64_at(entry_offsets::OFFSET)).ok()?;
        let end = start.checked_add(usize::try_from(u64_at(entry_offsets::SIZE)).ok()?)?;
        (end <= bytes.len()).then_some(start..end)
    })
}

/// SHA-256 of `bytes` with the content-hash field and the signature section (each table entry
/// of kind Signature whose range is inside `bytes`) zero: the H35 S4 step-2 rule (the same
/// rule as the unit_loader target).
fn content_hash(bytes: &[u8]) -> [u8; 32] {
    let mut copy = bytes.to_vec();
    copy[offsets::CONTENT_HASH..offsets::CONTENT_HASH + 32].fill(0);
    let count = u32::from_le_bytes(
        bytes[offsets::SECTION_COUNT..offsets::SECTION_COUNT + 4]
            .try_into()
            .unwrap(),
    )
    .min(MAX_SECTIONS) as usize;
    for i in 0..count {
        let at = SECTION_TABLE_OFFSET + i * SECTION_ENTRY_SIZE;
        let Some(e) = bytes.get(at..at + SECTION_ENTRY_SIZE) else {
            break;
        };
        let u64_at = |o: usize| u64::from_le_bytes(e[o..o + 8].try_into().unwrap());
        let kind = u32::from_le_bytes(e[..4].try_into().unwrap());
        let (start, size) = (u64_at(entry_offsets::OFFSET), u64_at(entry_offsets::SIZE));
        if kind == SectionKind::Signature as u32
            && let Some(end) = start
                .checked_add(size)
                .filter(|&end| end <= bytes.len() as u64)
        {
            copy[start as usize..end as usize].fill(0);
        }
    }
    sha256(&copy)
}
