//! The startup snapshot blob (`ep9_unit::snapshot`, C1-a): golden files, round trips, one case
//! per refusal and a bounded loop of random byte changes.
//!
//! - `snapshot-v1.hex`: [`sample`] as `write_blob` writes it. Each field has its own value, so
//!   a moved field shows in the diff.
//! - `snapshot-layout.txt`: `snapshot::layout_text()`, the whole format.
//! - `snapshot-history.txt`: one line per format version, `<version> <SHA-256 of the layout
//!   text>`. A format change without a `FORMAT_VERSION` bump fails here, even after the other
//!   two files are blessed again.
//!
//! `EP9_BLESS=1 cargo test -p ep9_unit --test snapshot` rewrites the first two files and appends
//! a line for a new format version; it never rewrites a history line.
//!
//! The tests change bytes at the offsets of the format text, written here as numbers, and
//! compute the header hash on their own ([`rehash`]), so a wrong offset or hash in the library
//! cannot hide behind the same error here.

mod common;

use common::{Rng, blessing, check_golden, hexdump, read_golden, write_golden};
use ep9_bytecode::sha256;
use ep9_unit::snapshot::*;
use ep9_unit::{Contract, ENGINE_BUILD_ID, HostInfo, Versions};

/// The header hash field: bytes 40..72.
const HASH_AT: usize = 40;
/// The first table entry.
const TABLE_AT: usize = 160;
/// One table entry.
const ENTRY: usize = 64;
/// The table end: 160 + 6 x 64.
const END: usize = 544;
/// The total size field, u64.
const TOTAL_AT: usize = 16;
/// The root-shape hash field, 8 bytes.
const ROOT_SHAPES_AT: usize = 128;
/// The engine build id field, 16 bytes.
const BUILD_ID_AT: usize = 72;
/// The first contract version, u32; the 10 versions follow in `Contract::ALL` order.
const VERSIONS_AT: usize = 88;
/// The log2 heap page size, u8.
const PAGE_AT: usize = 33;

fn sample_key() -> BuildKey {
    BuildKey {
        engine_build_id: core::array::from_fn(|i| 0xa0 + i as u8),
        versions: Versions {
            bytecode_abi: 0x21,
            value_encoding: 0x22,
            object_layout: 0x23,
            barrier: 0x24,
            frame: 0x25,
            ic: 0x26,
            deopt_meta: 0x27,
            fact_schema: 0x28,
            builtin_abi: 0x29,
            vm_layout: 0x2a,
        },
        heap_page_log2: 18,
    }
}

/// `n` words whose bytes count up from `tag`.
fn words(tag: u8, n: usize) -> Vec<u8> {
    (0..n * 8).map(|i| tag.wrapping_add(i as u8)).collect()
}

/// The sample sections: every kind but `external_refs` holds words; `external_refs` is empty.
fn sample_sections() -> [Vec<u8>; SECTION_COUNT] {
    [
        words(0x10, 3),
        words(0x30, 2),
        words(0x50, 1),
        words(0x70, 2),
        Vec::new(),
        words(0x90, 4),
    ]
}

fn refs(s: &[Vec<u8>; SECTION_COUNT]) -> [&[u8]; SECTION_COUNT] {
    core::array::from_fn(|i| s[i].as_slice())
}

fn sample() -> Vec<u8> {
    write_blob(&sample_key(), refs(&sample_sections())).expect("the sample is valid")
}

/// Writes the header hash of `b` again: SHA-256 of bytes 0..544 with 40..72 as zero. A blob
/// shorter than 544 bytes is left as it is.
fn rehash(b: &mut [u8]) {
    if b.len() < END {
        return;
    }
    let mut h = b[..END].to_vec();
    h[HASH_AT..HASH_AT + 32].fill(0);
    let d = sha256::sha256(&h);
    b[HASH_AT..HASH_AT + 32].copy_from_slice(&d);
}

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn get_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The table entry of `kind`.
fn entry(kind: Kind) -> usize {
    TABLE_AT + (kind as usize - 1) * ENTRY
}

/// `b` with the build key fields of `key` (the build id, the 10 versions, the page size) and
/// the header hash written again.
fn with_key(mut b: Vec<u8>, key: &BuildKey) -> Vec<u8> {
    b[BUILD_ID_AT..BUILD_ID_AT + 16].copy_from_slice(&key.engine_build_id);
    for (i, c) in Contract::ALL.into_iter().enumerate() {
        put_u32(&mut b, VERSIONS_AT + 4 * i, key.versions.get(c));
    }
    b[PAGE_AT] = key.heap_page_log2;
    rehash(&mut b);
    b
}

/// [`read_layout`] of the sample after `change` and a [`rehash`].
fn layout_after(change: impl FnOnce(&mut Vec<u8>)) -> Result<(), BadSnapshot> {
    let mut b = sample();
    change(&mut b);
    rehash(&mut b);
    read_layout(&b).map(|_| ())
}

/// The bytes of a hex dump of [`hexdump`]'s form.
fn unhex(dump: &str) -> Vec<u8> {
    dump.lines()
        .flat_map(|l| l.split_whitespace().skip(1))
        .map(|h| u8::from_str_radix(h, 16).expect("hex byte"))
        .collect()
}

#[test]
fn the_offsets_here_are_the_library_offsets() {
    assert_eq!(HASH_AT, offsets::HEADER_HASH);
    assert_eq!(TABLE_AT, TABLE_OFFSET);
    assert_eq!(ENTRY, ENTRY_SIZE);
    assert_eq!(END, TABLE_END);
    assert_eq!(TOTAL_AT, offsets::TOTAL_SIZE);
    assert_eq!(ROOT_SHAPES_AT, offsets::ROOT_SHAPES);
    assert_eq!(BUILD_ID_AT, offsets::ENGINE_BUILD_ID);
    assert_eq!(VERSIONS_AT, offsets::VERSIONS);
    assert_eq!(PAGE_AT, offsets::HEAP_PAGE_LOG2);
    assert_eq!(&MAGIC, b"\x89EP9SN\r\n");
    assert_eq!(SECTION_COUNT, 6);
}

#[test]
fn sample_blob_bytes() {
    check_golden("snapshot-v1.hex", &hexdump(&sample()));
}

/// The golden bytes, read back: they validate against the sample key and hold the sample
/// sections. This reads the committed file, not the writer's output.
#[test]
fn the_golden_blob_validates_and_holds_the_sample_sections() {
    if blessing() {
        return; // sample_blob_bytes may be writing the file now
    }
    let bytes = unhex(&read_golden("snapshot-v1.hex"));
    let blob = validate(&bytes, &sample_key()).expect("the golden blob validates");
    let sections = sample_sections();
    for k in Kind::ALL {
        assert_eq!(blob.section(k), &sections[k.index()][..], "{}", k.name());
    }
    assert_eq!(blob.header().key, sample_key());
    assert_eq!(&blob.id()[..], &bytes[HASH_AT..HASH_AT + 32]);
}

#[test]
fn layout_text_matches_the_golden_file() {
    check_golden("snapshot-layout.txt", &layout_text());
}

/// The history state for (`version`, `fingerprint`): `Ok(true)` when the last line is that
/// pair, `Ok(false)` when `version` is new (a bless appends it), and `Err` when the format
/// changed under a version that the history has, or the file is malformed.
fn history_state(history: &str, version: u32, fingerprint: &str) -> Result<bool, String> {
    let mut entries: Vec<(u32, String)> = Vec::new();
    for line in history
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let mut parts = line.split_whitespace();
        let v: u32 = parts
            .next()
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| format!("bad history line {line:?}"))?;
        let fp = parts
            .next()
            .ok_or_else(|| format!("bad history line {line:?}"))?;
        if let Some(&(last, _)) = entries.last()
            && v <= last
        {
            return Err(format!(
                "format version {v} follows {last} in snapshot-history.txt"
            ));
        }
        entries.push((v, fp.to_string()));
    }
    match entries.iter().position(|(v, _)| *v == version) {
        Some(i) if entries[i].1 != fingerprint => Err(format!(
            "the snapshot format changed (fingerprint {fingerprint}) but FORMAT_VERSION is still \
             {version}. Bump FORMAT_VERSION in crates/ep9_unit/src/snapshot.rs and bless the \
             golden files again."
        )),
        Some(i) if i + 1 != entries.len() => Err(format!(
            "FORMAT_VERSION {version} is not the newest version in snapshot-history.txt"
        )),
        Some(_) => Ok(true),
        None => match entries.last() {
            Some(&(last, _)) if version < last => Err(format!(
                "FORMAT_VERSION {version} is older than {last} in snapshot-history.txt"
            )),
            _ => Ok(false),
        },
    }
}

#[test]
fn snapshot_history_pins_the_layout() {
    let fp = sha256::to_hex(&sha256::sha256(layout_text().as_bytes()));
    let text = read_golden("snapshot-history.txt");
    match history_state(&text, FORMAT_VERSION, &fp) {
        Ok(true) => {}
        Ok(false) if blessing() => {
            let mut out = if text.is_empty() {
                "# ep9 startup snapshot format history: <FORMAT_VERSION> <SHA-256 of \
                 snapshot-layout.txt>\n"
                    .to_string()
            } else {
                text
            };
            out.push_str(&format!("{FORMAT_VERSION} {fp}\n"));
            write_golden("snapshot-history.txt", &out);
        }
        Ok(false) => panic!(
            "FORMAT_VERSION {FORMAT_VERSION} is not in snapshot-history.txt; run with EP9_BLESS=1"
        ),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_format_change_without_a_version_bump_fails_the_history_check() {
    // An in-memory history, so a bless run that rewrites the file cannot race this test.
    let fp = sha256::to_hex(&sha256::sha256(layout_text().as_bytes()));
    let text = format!("# history\n{FORMAT_VERSION} {fp}\n");
    assert_eq!(history_state(&text, FORMAT_VERSION, &fp), Ok(true));
    let changed = layout_text().replace("header 136 24 reserved1", "header 136 25 reserved1");
    assert_ne!(changed, layout_text());
    let changed_fp = sha256::to_hex(&sha256::sha256(changed.as_bytes()));
    let e = history_state(&text, FORMAT_VERSION, &changed_fp).unwrap_err();
    assert!(e.contains("Bump FORMAT_VERSION"), "{e}");
    assert_eq!(
        history_state(&text, FORMAT_VERSION + 1, &changed_fp),
        Ok(false)
    );
    let two = format!("{text}{} {changed_fp}\n", FORMAT_VERSION + 1);
    assert!(history_state(&two, FORMAT_VERSION, &fp).is_err());
    assert!(history_state("2 aa\n1 bb\n", 2, "aa").is_err());
    assert!(history_state("1 aa\n1 aa\n", 1, "aa").is_err());
}

#[test]
fn the_sample_round_trips() {
    let bytes = sample();
    assert_eq!(bytes, sample(), "the writer is deterministic");
    let sections = sample_sections();
    let total: usize = sections.iter().map(Vec::len).sum();
    assert_eq!(bytes.len(), END + total);
    let verified = validate(&bytes, &sample_key()).expect("valid");
    let blob = *verified.blob();
    assert_eq!(validate_layout(&bytes, &sample_key()), Ok(blob));
    assert_eq!(read_layout(&bytes), Ok(blob));
    assert_eq!(blob.check_sections(), Ok(()));
    let h = blob.header();
    assert_eq!(h.total_size, bytes.len() as u64);
    assert_eq!(h.key, sample_key());
    assert_eq!(
        h.root_shapes[..],
        sha256::sha256(&sections[Kind::RootShapes.index()])[..8]
    );
    assert_eq!(&h.header_hash[..], &bytes[HASH_AT..HASH_AT + 32]);
    assert_eq!(blob.id(), h.header_hash);
    let mut at = END as u64;
    for (e, k) in blob.entries().iter().zip(Kind::ALL) {
        assert_eq!(e.kind, k);
        assert_eq!(e.offset, at, "{}", k.name());
        assert_eq!(e.size, sections[k.index()].len() as u64);
        assert_eq!(e.digest, sha256::sha256(&sections[k.index()]));
        assert_eq!(blob.section(k), &sections[k.index()][..]);
        at += e.size;
    }
    // The header hash is SHA-256 of bytes 0..544 with its own field as zero.
    let mut again = bytes.clone();
    again[HASH_AT..HASH_AT + 32].fill(0xee);
    rehash(&mut again);
    assert_eq!(again, bytes);
}

/// Random sections: each one round trips, and writing the sections that a blob holds gives the
/// blob again (one encoding per content).
#[test]
fn random_sections_round_trip() {
    let mut rng = Rng::new(0x5a9);
    let key = sample_key();
    for case in 0..300 {
        let sections: [Vec<u8>; SECTION_COUNT] = core::array::from_fn(|i| {
            let min = u64::from(!Kind::ALL[i].may_be_empty());
            let n = (min + rng.below(24)) as usize;
            (0..n * 8).map(|_| rng.next() as u8).collect()
        });
        let bytes = write_blob(&key, refs(&sections)).expect("valid sections");
        let blob = validate(&bytes, &key).unwrap_or_else(|e| panic!("case {case}: {e}"));
        let read: [&[u8]; SECTION_COUNT] = core::array::from_fn(|i| blob.section(Kind::ALL[i]));
        assert_eq!(read, refs(&sections), "case {case}");
        assert_eq!(write_blob(&key, read), Ok(bytes.clone()), "case {case}");
        let empty_shapes = sections[Kind::RootShapes.index()].is_empty();
        assert_eq!(
            blob.header().root_shapes == [0; 8],
            empty_shapes,
            "case {case}"
        );
    }
}

/// The key of this build is the key a unit is checked against. When the build id names one
/// source (a commit or `EP9_BUILD_ID`), a blob written with it validates here; when it does not
/// ("commit unknown": no git at build time), this build refuses to write or load a snapshot
/// (SB10). A git checkout takes the first branch; the lib test
/// `a_build_without_git_refuses_its_own_key` covers the second one in every build.
#[test]
fn a_blob_of_this_build_validates_here() {
    let host = HostInfo::current();
    let key = BuildKey::current();
    assert_eq!(key, BuildKey::of(&host));
    assert_eq!(key.engine_build_id, ENGINE_BUILD_ID);
    assert_eq!(key.versions, Versions::current());
    assert_eq!(key.versions.bytecode_abi, ep9_bytecode::ABI_VERSION);
    assert_eq!(key.heap_page_log2, host.heap_page_log2);
    let pinned = build_id_is_pinned();
    println!("build id pinned: {pinned}");
    let written = write_blob(&key, refs(&sample_sections()));
    if pinned {
        let bytes = written.expect("a pinned build writes its blob");
        assert!(validate(&bytes, &key).is_ok());
        // The sample key is not this build's key.
        assert_eq!(validate(&sample(), &key), Err(BadSnapshot::BuildId));
    } else {
        assert_eq!(written, Err(BadSnapshot::UnpinnedBuild));
        // The refusal comes first: a blob of another build and a blob that holds this
        // build's id (written as a test would, then given this build's id) are both refused.
        assert_eq!(validate(&sample(), &key), Err(BadSnapshot::UnpinnedBuild));
        let mut b = sample();
        b[BUILD_ID_AT..BUILD_ID_AT + 16].copy_from_slice(&ENGINE_BUILD_ID);
        rehash(&mut b);
        let blob = read_layout(&b).expect("the layout reads");
        assert_eq!(blob.header().key.engine_build_id, ENGINE_BUILD_ID);
        assert_eq!(
            check_binding(blob.header(), &key),
            Err(BadSnapshot::UnpinnedBuild)
        );
        assert_eq!(validate(&b, &key), Err(BadSnapshot::UnpinnedBuild));
    }
    // A key with another id is not this build's: SB10 does not touch it.
    assert!(write_blob(&sample_key(), refs(&sample_sections())).is_ok());
    assert!(validate(&sample(), &sample_key()).is_ok());
}

/// SB3: a blob whose layout reads but whose section bytes changed keeps the id of the
/// original. Only `validate` (the binding and the digests) makes a `Verified`, the loader's
/// input; `Blob::check_sections` gives `()`.
#[test]
fn only_checked_sections_give_a_verified_blob() {
    let key = sample_key();
    let base = sample();
    let good = validate(&base, &key).expect("valid");
    assert_eq!(read_layout(&base).unwrap().check_sections(), Ok(()));
    let sections = sample_sections();
    for k in Kind::ALL {
        assert_eq!(good.section(k), &sections[k.index()][..], "{}", k.name());
    }
    assert_eq!(good.header(), good.blob().header());
    assert_eq!(good.id(), good.blob().id());
    let heap = good.blob().entries()[Kind::Heap.index()];
    let mut b = base.clone();
    b[heap.offset as usize] ^= 1;
    let blob = validate_layout(&b, &key).expect("the layout and the binding hold");
    assert_eq!(blob.id(), good.id(), "the same id, other bytes");
    let digest = BadSnapshot::Section {
        kind: Kind::Heap,
        fault: SectionFault::Digest,
    };
    assert_eq!(blob.check_sections(), Err(digest));
    assert_eq!(validate(&b, &key), Err(digest));
}

/// A blob of another build key gives no `Verified` for this build's key on any public path:
/// `validate` is the only maker and checks the binding (SB10 first); `Blob::check_sections`
/// checks the digests only and gives `()`; the field is private (the `compile_fail` example
/// on `Verified`). Three other keys: another build id, this id with another version, this id
/// with another page size.
#[test]
fn a_blob_of_another_key_gives_no_verified_here() {
    let this = BuildKey::current();
    let pinned = build_id_is_pinned();
    let mut version = this;
    version.versions.bytecode_abi += 1;
    let mut page = this;
    page.heap_page_log2 += 1;
    let cases = [
        (sample_key(), BadSnapshot::BuildId),
        (
            version,
            BadSnapshot::Version {
                contract: Contract::BytecodeAbi,
                blob: version.versions.bytecode_abi,
                host: this.versions.bytecode_abi,
            },
        ),
        (
            page,
            BadSnapshot::PageSize {
                blob: page.heap_page_log2,
                host: this.heap_page_log2,
            },
        ),
    ];
    for (other, refusal) in cases {
        assert_ne!(other, this);
        // SB10 comes first: a build without a pinned id refuses its own key for any blob.
        let want = Err(if pinned {
            refusal
        } else {
            BadSnapshot::UnpinnedBuild
        });
        let bytes = with_key(sample(), &other);
        let blob = read_layout(&bytes).expect("the layout reads");
        assert_eq!(blob.header().key, other);
        // Every digest holds; the type says the result is no `Verified`.
        let digests: Result<(), BadSnapshot> = blob.check_sections();
        assert_eq!(digests, Ok(()), "{refusal}");
        assert_eq!(check_binding(blob.header(), &this), want, "{refusal}");
        assert_eq!(
            validate_layout(&bytes, &this).map(|_| ()),
            want,
            "{refusal}"
        );
        assert_eq!(validate(&bytes, &this).map(|_| ()), want, "{refusal}");
    }
}

#[test]
fn each_prefix_refusal() {
    let len = sample().len() as u64;
    for n in 0..32 {
        assert_eq!(
            read_layout(&sample()[..n]),
            Err(BadSnapshot::Truncated),
            "{n}"
        );
    }
    for i in 0..8 {
        assert_eq!(
            layout_after(|b| b[i] ^= 0x20),
            Err(BadSnapshot::Magic),
            "{i}"
        );
    }
    for v in [0, 2, u32::MAX] {
        assert_eq!(
            layout_after(|b| put_u32(b, 8, v)),
            Err(BadSnapshot::FormatVersion(v))
        );
    }
    for v in [0, 128, 256] {
        assert_eq!(
            layout_after(|b| put_u32(b, 12, v)),
            Err(BadSnapshot::HeaderSize(v))
        );
    }
    assert_eq!(
        layout_after(|b| put_u64(b, TOTAL_AT, len + 8)),
        Err(BadSnapshot::TotalSize {
            header: len + 8,
            blob: len
        })
    );
    assert_eq!(
        layout_after(|b| b.extend_from_slice(&[0; 8])),
        Err(BadSnapshot::TotalSize {
            header: len,
            blob: len + 8
        })
    );
    for v in [0, 5, 7, u32::MAX] {
        assert_eq!(
            layout_after(|b| put_u32(b, 24, v)),
            Err(BadSnapshot::SectionCount(v))
        );
    }
    for v in [0, 168, 256] {
        assert_eq!(
            layout_after(|b| put_u32(b, 28, v)),
            Err(BadSnapshot::TableOffset(v))
        );
    }
    // A consistent total size, but too short for the table.
    for n in [32, 160, 543] {
        assert_eq!(
            layout_after(|b| {
                b.truncate(n);
                put_u64(b, TOTAL_AT, n as u64);
            }),
            Err(BadSnapshot::Truncated),
            "{n}"
        );
    }
}

#[test]
fn each_header_refusal() {
    for a in [0, 2, 0xff] {
        assert_eq!(layout_after(|b| b[32] = a), Err(BadSnapshot::HashAlg(a)));
    }
    for at in (34..40).chain(136..160) {
        assert_eq!(
            layout_after(|b| b[at] = 1),
            Err(BadSnapshot::Reserved { at }),
            "{at}"
        );
    }
    // No rehash: a change in the hash field, a binding field, the root-shape field or the
    // table is a header hash mismatch.
    for at in [40, 71, 72, 88, 127, 33, 128, 135, TABLE_AT + 32, END - 1] {
        let mut b = sample();
        b[at] ^= 1;
        assert_eq!(read_layout(&b), Err(BadSnapshot::HeaderHash), "{at}");
    }
    // With a rehash: the root-shape field must be the hash of its section.
    assert_eq!(
        layout_after(|b| b[ROOT_SHAPES_AT] ^= 1),
        Err(BadSnapshot::RootShapes)
    );
    assert_eq!(
        layout_after(|b| b[ROOT_SHAPES_AT..ROOT_SHAPES_AT + 8].fill(0)),
        Err(BadSnapshot::RootShapes)
    );
    // An empty root-shape section needs 0 in the field.
    let mut s = sample_sections();
    s[Kind::RootShapes.index()].clear();
    let mut b = write_blob(&sample_key(), refs(&s)).unwrap();
    assert_eq!(&b[ROOT_SHAPES_AT..ROOT_SHAPES_AT + 8], &[0; 8]);
    b[ROOT_SHAPES_AT + 7] = 1;
    rehash(&mut b);
    assert_eq!(read_layout(&b), Err(BadSnapshot::RootShapes));
}

#[test]
fn each_entry_refusal() {
    let sec = |kind, fault| Err(BadSnapshot::Section { kind, fault });
    for kind in Kind::ALL {
        let at = entry(kind);
        for v in [0, 7, 0x100, u32::MAX] {
            assert_eq!(
                layout_after(|b| put_u32(b, at, v)),
                sec(kind, SectionFault::UnknownKind(v)),
                "{} kind {v}",
                kind.name()
            );
        }
        for other in Kind::ALL.into_iter().filter(|&k| k != kind) {
            assert_eq!(
                layout_after(|b| put_u32(b, at, other as u32)),
                sec(kind, SectionFault::WrongKind(other))
            );
        }
        for i in (4..8).chain(24..32) {
            assert_eq!(
                layout_after(|b| b[at + i] = 0x80),
                sec(kind, SectionFault::Reserved),
                "{} byte {i}",
                kind.name()
            );
        }
        for delta in [8i64, -8, 1] {
            let offset = (get_u64(&sample(), at + 8) as i64 + delta) as u64;
            assert_eq!(
                layout_after(|b| put_u64(b, at + 8, offset)),
                sec(kind, SectionFault::Offset)
            );
        }
        for size in [1u64, 4, 12] {
            assert_eq!(
                layout_after(|b| put_u64(b, at + 16, size)),
                sec(kind, SectionFault::Size)
            );
        }
        for size in [u64::MAX - 7, 1 << 40] {
            assert_eq!(
                layout_after(|b| put_u64(b, at + 16, size)),
                sec(kind, SectionFault::OutOfBounds)
            );
        }
        if !kind.may_be_empty() {
            assert_eq!(
                layout_after(|b| put_u64(b, at + 16, 0)),
                sec(kind, SectionFault::Empty)
            );
        }
    }
    // Two entries swapped: the first place holds kind 2.
    assert_eq!(
        layout_after(|b| {
            let first: Vec<u8> = b[TABLE_AT..TABLE_AT + ENTRY].to_vec();
            b.copy_within(TABLE_AT + ENTRY..TABLE_AT + 2 * ENTRY, TABLE_AT);
            b[TABLE_AT + ENTRY..TABLE_AT + 2 * ENTRY].copy_from_slice(&first);
        }),
        sec(Kind::Roots, SectionFault::WrongKind(Kind::Intrinsics))
    );
    // A section one word longer runs past the end; one word shorter leaves bytes after it.
    let heap = entry(Kind::Heap) + 16;
    let size = get_u64(&sample(), heap);
    assert_eq!(
        layout_after(|b| put_u64(b, heap, size + 8)),
        sec(Kind::Heap, SectionFault::OutOfBounds)
    );
    assert_eq!(
        layout_after(|b| put_u64(b, heap, size - 8)),
        Err(BadSnapshot::TrailingBytes)
    );
    // A shorter middle section moves the start of the next one.
    let fuses = entry(Kind::Fuses) + 16;
    assert_eq!(
        layout_after(|b| put_u64(b, fuses, 0)),
        sec(Kind::RootShapes, SectionFault::Offset)
    );
}

/// A section byte or a table digest changed (header hash written again): the layout reads,
/// and only the full check refuses it.
#[test]
fn each_digest_refusal() {
    let key = sample_key();
    let base = sample();
    let blob = read_layout(&base).unwrap();
    for kind in Kind::ALL {
        let e = blob.entries()[kind.index()];
        // The digest in the table.
        let mut b = base.clone();
        b[entry(kind) + 32] ^= 1;
        rehash(&mut b);
        assert!(validate_layout(&b, &key).is_ok(), "{}", kind.name());
        assert_eq!(
            validate(&b, &key),
            Err(BadSnapshot::Section {
                kind,
                fault: SectionFault::Digest
            })
        );
        // A byte of the section (the root-shape section also feeds the root_shapes field).
        if e.size > 0 {
            let mut b = base.clone();
            b[(e.offset + e.size - 1) as usize] ^= 0x40;
            rehash(&mut b);
            if kind == Kind::RootShapes {
                assert_eq!(read_layout(&b), Err(BadSnapshot::RootShapes));
            } else {
                assert!(validate_layout(&b, &key).is_ok(), "{}", kind.name());
                assert_eq!(
                    validate(&b, &key),
                    Err(BadSnapshot::Section {
                        kind,
                        fault: SectionFault::Digest
                    })
                );
            }
        }
    }
}

#[test]
fn each_binding_refusal() {
    let bytes = sample();
    let blob = sample_key();
    let mut key = blob;
    key.engine_build_id[15] ^= 1;
    assert_eq!(validate_layout(&bytes, &key), Err(BadSnapshot::BuildId));
    // The build id comes first, whatever else differs.
    key.heap_page_log2 += 1;
    key.versions.bytecode_abi += 1;
    assert_eq!(validate(&bytes, &key), Err(BadSnapshot::BuildId));
    for c in Contract::ALL {
        let mut key = blob;
        key.versions.set(c, blob.versions.get(c) + 1);
        let e = BadSnapshot::Version {
            contract: c,
            blob: blob.versions.get(c),
            host: blob.versions.get(c) + 1,
        };
        assert_eq!(validate_layout(&bytes, &key), Err(e), "{}", c.name());
        assert_eq!(validate(&bytes, &key), Err(e), "{}", c.name());
    }
    let mut key = blob;
    key.heap_page_log2 = 16;
    assert_eq!(
        validate(&bytes, &key),
        Err(BadSnapshot::PageSize { blob: 18, host: 16 })
    );
    let mut key = blob;
    key.versions.vm_layout += 1;
    key.heap_page_log2 = 16;
    assert!(matches!(
        validate(&bytes, &key),
        Err(BadSnapshot::Version {
            contract: Contract::VmLayout,
            ..
        })
    ));
    assert!(read_layout(&bytes).is_ok());
}

#[test]
fn the_writer_refuses_what_the_reader_refuses() {
    for kind in Kind::ALL {
        for len in [1, 4, 12] {
            let mut s = sample_sections();
            s[kind.index()] = vec![0; len];
            assert_eq!(
                write_blob(&sample_key(), refs(&s)),
                Err(BadSnapshot::Section {
                    kind,
                    fault: SectionFault::Size
                }),
                "{} {len}",
                kind.name()
            );
        }
        let mut s = sample_sections();
        s[kind.index()].clear();
        let written = write_blob(&sample_key(), refs(&s));
        if kind.may_be_empty() {
            let bytes = written.expect("may be empty");
            assert!(validate(&bytes, &sample_key()).is_ok());
        } else {
            assert_eq!(
                written,
                Err(BadSnapshot::Section {
                    kind,
                    fault: SectionFault::Empty
                })
            );
        }
    }
}

#[test]
fn every_truncation_and_extension_is_refused() {
    let key = sample_key();
    let base = sample();
    for n in 0..base.len() {
        assert!(read_layout(&base[..n]).is_err(), "length {n}");
        assert!(validate(&base[..n], &key).is_err(), "length {n}");
    }
    for extra in 1..=16 {
        let mut b = base.clone();
        b.resize(base.len() + extra, 0);
        assert!(validate(&b, &key).is_err(), "extra {extra}");
        // Also with total_size and the header hash written again: the bytes are after the
        // last section.
        let len = b.len() as u64;
        put_u64(&mut b, TOTAL_AT, len);
        rehash(&mut b);
        assert_eq!(
            read_layout(&b),
            Err(BadSnapshot::TrailingBytes),
            "extra {extra}"
        );
    }
    assert!(validate(&base, &key).is_ok());
}

/// The bounded fuzz loop: 1-4 random byte changes (half of them in the header and table), the
/// header hash written again in half the cases, a cut or added bytes in one case of 5. Every
/// byte of a blob is checked, so each changed blob is refused, none panics, and the blob that
/// is equal to its base again (the change undone, or only the header hash changed and then
/// written again) validates.
#[test]
fn random_byte_changes_are_refused() {
    const CASES: u64 = 20_000;
    let key = sample_key();
    let mut rng = Rng::new(0xc1a);
    let big: [Vec<u8>; SECTION_COUNT] =
        core::array::from_fn(|i| (0..(8 + 8 * i) * 8).map(|_| rng.next() as u8).collect());
    let bases = [sample(), write_blob(&key, refs(&big)).unwrap()];
    let mut refused = std::collections::BTreeMap::<String, u64>::new();
    let mut accepted = 0;
    for case in 0..CASES {
        let base = &bases[(case % 2) as usize];
        let mut m = base.clone();
        for _ in 0..1 + rng.below(4) {
            let span = if rng.below(2) == 0 { END } else { m.len() };
            let at = rng.below(span as u64) as usize;
            m[at] = rng.next() as u8;
        }
        if rng.below(2) == 0 {
            rehash(&mut m);
        }
        match rng.below(10) {
            0 => m.truncate(rng.below(m.len() as u64) as usize),
            1 => m.extend((0..1 + rng.below(16)).map(|_| rng.next() as u8)),
            _ => {}
        }
        let got = validate(&m, &key);
        if m == *base {
            assert!(got.is_ok(), "case {case}: the base is refused: {got:?}");
            accepted += 1;
        } else {
            let e = got.expect_err(&format!("case {case}: a changed blob is accepted"));
            let name = format!("{e:?}");
            let class = name.split([' ', '(', '{']).next().unwrap_or("").to_string();
            *refused.entry(class).or_default() += 1;
        }
    }
    println!("{CASES} cases: {accepted} equal to the base and accepted; refused: {refused:?}");
    assert!(
        refused.len() >= 8,
        "the loop reaches few checks: {refused:?}"
    );
}

/// Random bytes, some with a valid prefix: the reader never panics.
#[test]
fn random_bytes_never_panic() {
    let mut rng = Rng::new(0xb10b);
    for case in 0..5_000 {
        let len = rng.below(1_200) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        if case % 2 == 0 && len >= 32 {
            b[..8].copy_from_slice(&MAGIC);
            put_u32(&mut b, 8, FORMAT_VERSION);
            put_u32(&mut b, 12, HEADER_SIZE as u32);
            put_u64(&mut b, TOTAL_AT, len as u64);
            put_u32(&mut b, 24, SECTION_COUNT as u32);
            put_u32(&mut b, 28, TABLE_OFFSET as u32);
        }
        assert!(read_layout(&b).is_err(), "case {case}");
    }
}

/// Each refusal prints a line that names the check.
#[test]
fn refusals_print_one_line() {
    let errors = [
        BadSnapshot::Truncated,
        BadSnapshot::Magic,
        BadSnapshot::FormatVersion(2),
        BadSnapshot::HeaderSize(256),
        BadSnapshot::TotalSize { header: 1, blob: 2 },
        BadSnapshot::SectionCount(7),
        BadSnapshot::TableOffset(168),
        BadSnapshot::HashAlg(2),
        BadSnapshot::Reserved { at: 34 },
        BadSnapshot::Section {
            kind: Kind::Heap,
            fault: SectionFault::WrongKind(Kind::Roots),
        },
        BadSnapshot::TrailingBytes,
        BadSnapshot::HeaderHash,
        BadSnapshot::RootShapes,
        BadSnapshot::UnpinnedBuild,
        BadSnapshot::BuildId,
        BadSnapshot::Version {
            contract: Contract::BytecodeAbi,
            blob: 7,
            host: 8,
        },
        BadSnapshot::PageSize { blob: 18, host: 16 },
    ];
    for e in errors {
        let s = e.to_string();
        assert!(s.contains("snapshot") && !s.contains('\n'), "{s}");
    }
    assert_eq!(
        BadSnapshot::Section {
            kind: Kind::Heap,
            fault: SectionFault::WrongKind(Kind::Roots)
        }
        .to_string(),
        "snapshot: section heap holds kind 1 (roots)"
    );
}

// ---- a snapshot of this build, and its form inside a program file --------------------------------

fn leak(b: Vec<u8>) -> &'static [u8] {
    Vec::leak(b)
}

/// The snapshot of an isolate with no builtins but those of the VM.
fn built() -> Vec<u8> {
    build(None).expect("a snapshot of this build")
}

/// Both ways to a snapshot start an isolate that runs code: every byte checked (a file), and the sum
/// (the data of the program).
#[test]
fn a_built_snapshot_starts_an_isolate() {
    let blob = leak(built());
    let checked = validate(blob, &BuildKey::current()).unwrap().sections();
    let embedded = Embedded::open(leak(embed(blob))).unwrap();
    assert_eq!(embedded.blob().bytes(), blob);
    assert_eq!(embedded.sections(), checked);
    // SAFETY: `build` of this process made the bytes for no table.
    let snapshot = unsafe { ep9_vm::Snapshot::new(checked, None) };
    let (config, exec) = (Default::default(), Default::default());
    let mut iso = ep9_vm::Isolate::from_snapshot(config, exec, Some(snapshot)).unwrap();
    assert!(iso.started_from_snapshot());
    let undefined = iso.with_cx(|cx| {
        let g = cx.global();
        let v = cx.get(g, "undefined")?;
        cx.to_rust_string(v)
    });
    assert_eq!(undefined.unwrap(), "undefined");
    assert_eq!(built(), blob, "each build gives the same bytes");
}

/// An embedded blob with a byte changed, cut off or added, with two words that changed their places, or
/// of another build, is refused.
#[test]
fn a_damaged_or_foreign_embedded_snapshot_is_refused() {
    // Sections of this build's key that no isolate made: Miri cannot make one.
    let mut sections = sample_sections();
    sections[Kind::Heap as usize - 1] = words(0x90, 200);
    let blob = write_blob(&BuildKey::current(), refs(&sections)).unwrap();
    let good = embed(&blob);
    let open = |b: Vec<u8>| Embedded::open(leak(b)).map(|_| ());
    assert_eq!(open(good.clone()), Ok(()));
    let mut rng = Rng::new(0x5eed);
    for _ in 0..200 {
        let mut b = good.clone();
        let at = rng.next() as usize % b.len();
        b[at] ^= 1 << (rng.next() % 8);
        assert_eq!(open(b), Err(BadSnapshot::Sum), "byte {at}");
    }
    for cut in [0, 7] {
        assert_eq!(open(good[..cut].to_vec()), Err(BadSnapshot::Truncated));
    }
    for cut in [8, 9, 40, 8 + END, good.len() - 8, good.len() - 1] {
        assert_eq!(open(good[..cut].to_vec()), Err(BadSnapshot::Sum), "{cut}");
    }
    assert_eq!(open([&good[..], &[0; 8]].concat()), Err(BadSnapshot::Sum));
    // Words 32 bytes apart are in one lane of the sum.
    let (a, z) = (8 + END, 8 + END + 32);
    let mut swapped = good.clone();
    let differ = (0..100).find(|i| good[a + 8 * i..][..8] != good[z + 8 * i..][..8]);
    let i = 8 * differ.expect("two words that differ");
    for k in 0..8 {
        swapped.swap(a + i + k, z + i + k);
    }
    assert_eq!(open(swapped), Err(BadSnapshot::Sum));
    // A right sum does not help a blob of another build, of another contract or with a broken table.
    let mut key = BuildKey::current();
    key.engine_build_id[3] ^= 1;
    let foreign = embed(&with_key(blob.clone(), &key));
    assert!(names_this_build(&good) && !names_this_build(&foreign));
    assert!(!names_this_build(&[]) && !names_this_build(&good[..8 + END - 1]));
    assert_eq!(open(foreign), Err(BadSnapshot::BuildId));
    let mut key = BuildKey::current();
    key.versions.object_layout += 1;
    let other = open(embed(&with_key(blob.clone(), &key)));
    assert!(matches!(other, Err(BadSnapshot::Version { .. })));
    let mut broken = blob;
    put_u64(&mut broken, entry(Kind::Heap) + 8, 0);
    let heap = open(embed(&broken));
    let fault = SectionFault::Offset;
    let kind = Kind::Heap;
    assert_eq!(heap, Err(BadSnapshot::Section { kind, fault }));
}
