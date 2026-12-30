//! The readers of the startup snapshot: `ep9_unit::snapshot::validate` (a file: every byte checked) and
//! `Embedded::open` (the data of the program: header, build key and a sum). Month-end fuzz only
//! (docs/plan/10-quality.md, "snapshot loader"); it is not in FUZZ_SMOKE.
//!
//! ```text
//! input: byte 0 = mode, then
//!   mode bit 0 clear: raw form, the bytes of an embedded blob
//!   mode bit 0 set:   edit form, on the snapshot of this build (`build(None)`, made once): 5 bytes per
//!                     edit, a u32 LE place (modulo the length) and a byte for the xor there
//!   mode bit 1: then write the header hash again    mode bit 2: then write the sum again
//! ```
//!
//! crash = a panic or an abort, or one of:
//! - `validate` takes a blob whose sections are not those of this build, or refuses the unchanged one;
//! - `open` takes bytes that differ from the good ones in one word;
//! - `open` refuses the unchanged bytes, or gives sections of another size than `validate_layout`.
//!
//! No bytes of this target go into `Snapshot::new`: its caller vouches for them (the loader trusts the
//! words of the heap section, as the program trusts its own code).
#![no_main]

use std::sync::OnceLock;

use ep9_bytecode::sha256::sha256;
use ep9_unit::snapshot::{BuildKey, Embedded, build, embed, validate, validate_layout};
use libfuzzer_sys::fuzz_target;

/// The bytes of the sum, in front of the blob.
const SUM: usize = 8;
/// The header hash of a blob, and the end of the bytes that it covers.
const HASH: std::ops::Range<usize> = 40..72;
const END: usize = 544;

fn good() -> &'static [u8] {
    static GOOD: OnceLock<Vec<u8>> = OnceLock::new();
    GOOD.get_or_init(|| embed(&build(None).expect("a snapshot of this build")))
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let good = good();
    let mut bytes = rest.to_vec();
    if mode & 1 != 0 {
        bytes = good.to_vec();
        for e in rest.chunks_exact(5) {
            let at = u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize % bytes.len();
            bytes[at] ^= e[4];
        }
    }
    if mode & 2 != 0 && bytes.len() >= SUM + END {
        let mut head = bytes[SUM..SUM + END].to_vec();
        head[HASH].fill(0);
        bytes[SUM + HASH.start..SUM + HASH.end].copy_from_slice(&sha256(&head));
    }
    if mode & 4 != 0 && bytes.len() >= SUM {
        bytes = embed(&bytes[SUM..]);
    }

    let key = BuildKey::current();
    if let Some(blob) = bytes.get(SUM..) {
        match validate(blob, &key) {
            Ok(v) => {
                let want = validate(&good[SUM..], &key).expect("the good blob");
                assert!(v.sections() == want.sections(), "other sections");
            }
            Err(e) => assert!(*blob != good[SUM..], "the good blob is refused: {e}"),
        }
    }

    // SAFETY: `open` needs data of the program. Nothing that borrows from it lives longer than `bytes`:
    // `opened` and its sections end in this block.
    let data: &'static [u8] = unsafe { core::slice::from_raw_parts(bytes.as_ptr(), bytes.len()) };
    match Embedded::open(data) {
        Ok(opened) => {
            let sizes = opened.sections().map(<[u8]>::len);
            if let Ok(layout) = validate_layout(&data[SUM..], &key) {
                assert_eq!(layout.bytes().len(), opened.blob().bytes().len());
            }
            assert!(sizes.iter().sum::<usize>() <= data.len());
            let words = |b: &'static [u8]| b.as_chunks::<8>().0.iter();
            let differ = words(data).zip(words(good)).filter(|(a, b)| a != b);
            let same_size = data.len() == good.len();
            assert!(!(same_size && differ.count() == 1), "one changed word");
        }
        Err(e) => assert!(data != good, "the good bytes are refused: {e}"),
    }
});
