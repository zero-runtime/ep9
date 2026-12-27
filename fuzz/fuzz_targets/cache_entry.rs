//! The code cache entry reader (A1, a1-design.md sections 3.3 and 6): `ep9_unit::cache::
//! read_entry` (steps 1-7 of the cache module doc) on fuzzed entry bytes, with no file I/O.
//! Month-end fuzz only (docs/plan/10-quality.md, the monthly runs); it is not in FUZZ_SMOKE.
//!
//! ```text
//! input: byte 0 = mode, bytes 1-2 = text length n (u16 LE), n bytes of text (UTF-8, else
//!        skip), then the rest
//!   mode bits 0-1: the kind (script, completion, module, commonjs); bit 2: strict asked;
//!   bit 3: the TypeScript bit asked; bit 7: fix-up form (below)
//! key = Key::new(BUILD, ABI_VERSION, Request(kind, flags, text))   (a refused request: skip)
//! raw form:    entry = the rest
//! fix-up form: unit = the rest; when it holds a whole CompiledUnit header, write BUILD into
//!              its build id and its content hash over the result; entry = encode_entry(key,
//!              unit). So a mutation reaches steps 4-7, not only the envelope and the key.
//! read_entry(entry, key, BUILD, text)
//!   Err(reason)  fine (the cache deletes the file and compiles)
//!   Ok(unit)     unit fits the key and the text, has BUILD and the text attached (with the
//!                TypeScript bit: a text of its own with the same length), and the entry that a
//!                store of it writes reads back to an equal unit
//! crash = a panic or an abort anywhere, or an Ok unit that breaks the rule above
//! ```
//!
//! The target never enables the `aot` feature of ep9_unit (the unit writer, H27), as unit_loader.
#![no_main]

use ep9_bytecode::{ABI_VERSION, HEADER_SIZE, compute_content_hash, header_offsets, unit_flags};
use ep9_unit::bunit;
use ep9_unit::cache::{
    Key, Kind, Request, encode_entry, entry_unit_bytes, read_entry, unit_fits_key,
};
use libfuzzer_sys::fuzz_target;

/// The engine build id of the reader (any fixed value: the entry's unit gets it in the fix-up
/// form).
const BUILD: [u8; 16] = *b"ep9-fuzz-a1-cc1\0";

fuzz_target!(|data: &[u8]| {
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let Some((len, rest)) = rest.split_first_chunk::<2>() else {
        return;
    };
    let n = usize::from(u16::from_le_bytes(*len)).min(rest.len());
    let (text, rest) = rest.split_at(n);
    let Ok(text) = std::str::from_utf8(text) else {
        return;
    };
    let kind = Kind::ALL[usize::from(mode & 3)];
    let Ok(req) = Request::js(kind, mode & 4 != 0, text) else {
        return;
    };
    let flags = req.flags()
        | if mode & 8 != 0 {
            unit_flags::TYPESCRIPT
        } else {
            0
        };
    let Ok(req) = Request::new(kind, flags, text) else {
        return;
    };
    let key = Key::new(&BUILD, ABI_VERSION, &req);
    let entry = if mode & 0x80 != 0 {
        let mut unit = rest.to_vec();
        if unit.len() >= HEADER_SIZE {
            let id = header_offsets::BUILD_ID;
            unit[id..id + 16].copy_from_slice(&BUILD);
            let hash = compute_content_hash(&unit);
            let at = header_offsets::CONTENT_HASH;
            unit[at..at + 32].copy_from_slice(&hash);
        }
        encode_entry(&key, &unit)
    } else {
        rest.to_vec()
    };
    let Ok(unit) = read_entry(&entry, &key, &BUILD, text) else {
        return;
    };
    assert_eq!(unit.header.engine_build_id, BUILD, "a hit of another build");
    assert!(
        unit_fits_key(&unit, &key),
        "a hit that does not fit its key"
    );
    if flags & unit_flags::TYPESCRIPT == 0 {
        assert!(
            bunit::fits_text(&unit, text, flags),
            "a hit of another text"
        );
        assert_eq!(unit.source.as_deref(), Some(text), "a hit without its text");
    } else {
        let own = unit.source.as_deref().map(str::len);
        assert_eq!(own, Some(text.len()), "a TypeScript hit without a text");
    }
    let again = encode_entry(&key, &entry_unit_bytes(&unit, &BUILD));
    match read_entry(&again, &key, &BUILD, text) {
        Ok(u) => assert!(u == unit, "a stored hit reads back to another unit"),
        Err(r) => panic!("a stored hit does not read back: {r}"),
    }
});
