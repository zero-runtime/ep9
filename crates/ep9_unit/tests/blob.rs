//! The unit writer (feature `aot`; a1-design.md section 4.3): it gives the bytes of the tests'
//! own encoder (`tests/common/mod.rs`, the oracle), it refuses what `check` refuses, and an A1
//! unit it writes loads and opens to the compiled unit.
#![cfg(feature = "aot")]

mod a1;
mod common;

use a1::*;
use common::*;
use ep9_unit::blob::{WriteError, a1_header, write_container, write_unit};
use ep9_unit::bunit::{self, Opened};
use ep9_unit::cache::unit_source_flags;
use ep9_unit::*;

const TEXT: &str = "var x = 1;\nfunction add(a, b) { return a + b; }\nprint(add(x, 2));\n";

type Named<'a> = Vec<(SectionKind, &'a [u8])>;
type Extensions<'a> = Vec<(ExtensionEntry, &'a [u8])>;

fn parts(t: &TestUnit) -> (Named<'_>, Extensions<'_>) {
    // The writer sorts: give the sections in reverse order.
    let named = t
        .sections
        .iter()
        .rev()
        .map(|(k, d)| (*k, d.as_slice()))
        .collect();
    let ext = t
        .extensions
        .iter()
        .rev()
        .map(|(e, d)| (*e, d.as_slice()))
        .collect();
    (named, ext)
}

fn samples(host: &HostInfo) -> Vec<TestUnit> {
    let mut with_ext = TestUnit::small(host);
    with_ext.extensions = vec![
        extension(0x101, false, 3, filler(20, 13)),
        extension(0x200, true, 16, filler(21, 5)),
        extension(0x150, false, 12, filler(22, 0)),
    ];
    vec![
        TestUnit::small(host),
        TestUnit::native(host),
        TestUnit::small(host).without(SectionKind::Facts),
        with_ext,
    ]
}

#[test]
fn writer_equals_the_test_encoder() {
    for host in [synthetic_host(), HostInfo::current()] {
        for t in samples(&host) {
            let (named, ext) = parts(&t);
            let written = write_container(&t.header, &named, &ext).expect("writes");
            assert_eq!(written, t.encode());
            assert_eq!(check(&written, &host), check(&t.encode(), &host));
        }
    }
    let host = test_host();
    let unit = compile(&script(TEXT)).unwrap();
    let written = write_unit(&unit, TEXT, &host).unwrap();
    assert_eq!(written, bytecode_unit(&unit, TEXT, &host).encode());
    let flags = unit_source_flags(&unit.header);
    assert_eq!(UnitHeader::decode(&written).unwrap().source_flags, flags);
    let mut h = a1_header(&host, flags);
    h.total_size = written.len() as u64;
    h.section_count = 2;
    h.content_hash = UnitHeader::decode(&written).unwrap().content_hash;
    assert_eq!(UnitHeader::decode(&written).unwrap(), h);
}

/// An A1 unit loads on its host and opens to the compiled unit; on a host with a snapshot it is
/// NATIVE-N/A (root_shapes 0 in the header).
#[test]
fn an_a1_unit_opens_to_the_compiled_unit() {
    let host = test_host();
    for (kind, text) in [
        (ep9_unit::cache::Kind::Script, TEXT),
        (
            ep9_unit::cache::Kind::Module,
            "export const a = 1;\nexport function f() { return a; }\n",
        ),
    ] {
        let req = ep9_unit::cache::Request::js(kind, false, text).unwrap();
        let unit = compile(&req).unwrap();
        let bytes = write_unit(&unit, text, &host).unwrap();
        assert_eq!(check(&bytes, &host), Outcome::Load);
        let Opened::Load(u) = bunit::open(&bytes, &host) else {
            panic!("load");
        };
        assert_same_unit(&u, &unit);
        let mut snap = host;
        snap.root_shapes = *b"snapshot";
        assert_eq!(bunit::open(&bytes, &snap).outcome_name(), "native-n/a");
    }
}

#[test]
fn the_writer_refuses_what_check_refuses() {
    let host = synthetic_host();
    let base = TestUnit::small(&host);
    let try_write = |t: &TestUnit| {
        let (named, ext) = parts(t);
        write_container(&t.header, &named, &ext)
    };
    let mut t = base.clone();
    t.header.header_flags = 2;
    assert_eq!(try_write(&t), Err(WriteError::HeaderFlags(2)));
    let mut t = base.clone();
    t.header.source_flags = 3;
    assert_eq!(try_write(&t), Err(WriteError::SourceFlags(3)));
    let t = base.clone().without(SectionKind::Source);
    assert_eq!(try_write(&t), Err(WriteError::Missing(SectionKind::Source)));
    let t = base
        .clone()
        .without(SectionKind::Source)
        .without(SectionKind::Facts);
    assert_eq!(try_write(&t), Err(WriteError::SectionCount(1)));
    let mut t = base.clone();
    t.sections.push((SectionKind::Facts, vec![1]));
    assert_eq!(
        try_write(&t),
        Err(WriteError::Duplicate(SectionKind::Facts))
    );
    let mut t = base.clone();
    t.sections.push((SectionKind::Deps, vec![1]));
    assert_eq!(try_write(&t), Err(WriteError::Reserved(SectionKind::Deps)));
    let mut t = base.clone();
    t.header.header_flags = header_flags::SIGNED;
    assert_eq!(try_write(&t), Err(WriteError::Signature));
    let t = TestUnit::native(&host).without(SectionKind::Signature);
    assert_eq!(try_write(&t), Err(WriteError::Signature));
    let mut t = base.clone();
    t.extensions = vec![
        extension(0x100, false, 3, vec![]),
        extension(0x100, true, 3, vec![]),
    ];
    assert_eq!(try_write(&t), Err(WriteError::DuplicateExtension(0x100)));
    let mut t = base.clone();
    t.extensions = vec![extension(0xff, false, 3, vec![])];
    assert_eq!(try_write(&t), Err(WriteError::ExtensionKind(0xff)));
    let mut t = base.clone();
    t.extensions = vec![extension(0x100, false, 2, vec![])];
    assert_eq!(try_write(&t), Err(WriteError::ExtensionAlign(2)));
    let mut t = base;
    t.extensions = (0..63)
        .map(|i| extension(0x100 + i, false, 3, vec![]))
        .collect();
    assert_eq!(try_write(&t), Err(WriteError::SectionCount(66)));
}

#[test]
fn write_unit_refuses_a_source_that_is_not_the_units() {
    let host = test_host();
    let unit = compile(&script(TEXT)).unwrap();
    let same_len = TEXT.replace("x = 1", "x = 2");
    assert_eq!(
        write_unit(&unit, &same_len, &host),
        Err(WriteError::Disagree("a second source copy"))
    );
    let mut no_copy: ep9_bytecode::CompiledUnit = (*unit).clone();
    no_copy.source = None;
    assert_eq!(
        write_unit(&no_copy, &same_len, &host),
        Err(WriteError::Disagree("source hash"))
    );
    assert_eq!(
        write_unit(&no_copy, &format!("{TEXT} "), &host),
        Err(WriteError::Disagree("source length"))
    );
    // The same unit with no source inside writes the same bytes.
    assert_eq!(
        write_unit(&no_copy, TEXT, &host).unwrap(),
        write_unit(&unit, TEXT, &host).unwrap()
    );
}

/// A TypeScript unit has two texts: the source section holds the file, the unit the text without the types.
#[test]
fn a_typescript_unit_keeps_the_text_of_the_file() {
    use ep9_bytecode::TsFlags;
    use ep9_frontend::{CompileOptions, Goal, compile_typescript};
    let host = test_host();
    let options = CompileOptions::default();
    let made =
        |text: &str| compile_typescript(text, Goal::Module, TsFlags::DEFAULT, options).unwrap();
    let text = "enum E { A = 1 }\nexport function f<T>(a: T): T { return a; }\nf(E.A);\n";
    let unit = made(text);
    let own = unit.source.clone().unwrap();
    assert!(own.len() == text.len() && *own != *text);
    let bytes = write_unit(&unit, text, &host).unwrap();
    let (opened, from) = bunit::open_with_text(&bytes, &host);
    assert_eq!(from, text);
    let Opened::Load(u) = opened else {
        panic!("load: {opened:?}");
    };
    assert_same_unit(&u, &unit);
    assert_eq!(u.source.as_deref(), Some(&*own));
    assert_eq!(bunit::stale_typescript(&u, from, text), None);
    // Only a type changed: the unit is of another text.
    let other = text.replacen("a: T", "a: E", 1);
    let why = Some("the text of the file is not the text of the unit");
    assert_eq!(bunit::stale_typescript(&u, from, &other), why);
    // Another build gets the text of the file, with its types.
    let mut newer = host;
    newer.engine_build_id = *b"another-build-id";
    match bunit::open(&bytes, &newer) {
        Opened::Source { source, flags, .. } => {
            assert_eq!((source, flags), (text, unit_source_flags(&unit.header)));
        }
        other => panic!("source: {other:?}"),
    }
    // A text with no types is there once; a text of another length and a JavaScript unit are refused.
    let plain = "export const n = 1;\n";
    let once = write_unit(&made(plain), plain, &host).unwrap();
    let Opened::Load(u) = bunit::open(&once, &host) else {
        panic!("load");
    };
    assert_eq!(bunit::stale_typescript(&u, plain, plain), None);
    assert_eq!(
        once.windows(plain.len())
            .filter(|w| *w == plain.as_bytes())
            .count(),
        1
    );
    assert_eq!(
        write_unit(&unit, &format!("{text} "), &host),
        Err(WriteError::Disagree("source length"))
    );
    let js = compile(&script(TEXT)).unwrap();
    let why = Some("the unit is of a JavaScript text");
    assert_eq!(bunit::stale_typescript(&js, TEXT, TEXT), why);
}

/// Eval code is never in a bytecode unit (row I9).
#[test]
fn write_unit_refuses_an_eval_unit() {
    let host = test_host();
    let text = "var e = 1;\ne + 1;\n";
    let unit = ep9_frontend::compile_eval(
        text,
        &ep9_bytecode::EvalContext::default(),
        ep9_frontend::CompileOptions::default(),
    )
    .expect("compiles");
    assert_eq!(write_unit(&unit, text, &host), Err(WriteError::EvalCode));
}
