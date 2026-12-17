//! Opening a bytecode unit (a1-design.md section 4.3): the outcomes of `bunit::open`, the
//! NATIVE-N/A rule (row E3, its ep9_unit half) and `fits_text`. The units are laid out by the
//! tests' own encoder (`tests/common/mod.rs`), so these tests run in every build.

mod a1;
mod common;

use a1::*;
use ep9_bytecode::unit_flags;
use ep9_unit::bunit::{self, OpenError, Opened};
use ep9_unit::cache::{Kind, Request};
use ep9_unit::*;

const TEXT: &str = "var x = 1;\nfunction add(a, b) { return a + b; }\nprint(add(x, 2));\n";

fn compiled(text: &str) -> ep9_bytecode::VerifiedUnit {
    compile(&script(text)).expect("compiles")
}

#[test]
fn a_unit_with_no_text_loads_and_equals_the_compiled_unit() {
    let host = test_host();
    let unit = compiled(TEXT);
    let bytes = bytecode_unit(&unit, TEXT, &host).encode();
    assert_eq!(check(&bytes, &host), Outcome::Load);
    let opened = bunit::open(&bytes, &host);
    assert_eq!(opened.outcome_name(), "load");
    let Opened::Load(u) = opened else {
        panic!("load: {opened:?}");
    };
    assert_same_unit(&u, &unit);
    assert_eq!(u.header.engine_build_id, host.engine_build_id);
}

/// A copy of the source inside the CompiledUnit that equals the source section is allowed
/// (an A1 writer puts none there).
#[test]
fn an_equal_source_copy_inside_is_allowed() {
    let host = test_host();
    let unit = compiled(TEXT);
    let mut t = bytecode_unit(&unit, TEXT, &host);
    let mut inner: ep9_bytecode::CompiledUnit = (*unit).clone();
    inner.header.engine_build_id = host.engine_build_id;
    t.sections[0].1 = inner.to_bytes();
    let bytes = t.encode();
    let Opened::Load(u) = bunit::open(&bytes, &host) else {
        panic!("load");
    };
    assert_same_unit(&u, &unit);
}

/// Row E3 (inv_e3_native_fields), the ep9_unit half (a1-adr-fill.md item 2, data part 2):
/// each step-4 field changed on a unit with no text section gives NATIVE-N/A from `open`, with
/// a unit equal to the compiled one; `check` still gives BYTECODE for it. A control unit with a
/// text section gives BYTECODE from `open` (the ep9_cli half, PR-C, checks the warning and
/// `--unit-strict`).
#[test]
fn inv_e3_native_fields() {
    let host = test_host();
    let unit = compiled(TEXT);
    let changes = step4_changes(&host);
    assert!(changes.len() >= 9 + 8, "9 versions and the native fields");
    for (name, change) in &changes {
        let mut t = bytecode_unit(&unit, TEXT, &host);
        change(&mut t);
        let bytes = t.encode();
        assert_eq!(check(&bytes, &host), Outcome::Bytecode, "{name}");
        match bunit::open(&bytes, &host) {
            Opened::NativeNa { unit: u, verdict } => {
                assert_eq!(verdict, verdict_of(&bytes, &host), "{name}");
                assert_same_unit(&u, &unit);
            }
            other => panic!("{name}: {other:?}"),
        }
        // Control: the same change on a unit with a text section.
        let mut t = bytecode_unit(&unit, TEXT, &host);
        t.sections.push((SectionKind::Text, common::filler(7, 64)));
        change(&mut t);
        let bytes = t.encode();
        let opened = bunit::open(&bytes, &host);
        assert_eq!(opened.outcome_name(), "bytecode", "{name}");
        assert!(opened.unit().is_some());
    }
    // A text section with every field equal: A1 still runs the bytecode (the verdict is
    // Load, or NoNativeForm while a native contract of this build is at version 0).
    let mut t = bytecode_unit(&unit, TEXT, &host);
    t.sections.push((SectionKind::Text, common::filler(8, 64)));
    let bytes = t.encode();
    match bunit::open(&bytes, &host) {
        Opened::Bytecode { verdict, .. } => {
            assert_eq!(verdict, verdict_of(&bytes, &host));
            assert!(matches!(verdict, Verdict::Load | Verdict::NoNativeForm(_)));
        }
        other => panic!("{other:?}"),
    }
}

fn verdict_of(bytes: &[u8], host: &HostInfo) -> Verdict {
    verdict(bytes, host)
}

/// SOURCE: another build id or bytecode ABI gives the source section and the header flags,
/// without decoding the bytecode section (it may be another ABI's).
#[test]
fn another_build_gives_the_source_section() {
    let host = test_host();
    let text = "'use strict';\nprint(1);\n";
    let unit = compiled(text);
    let mut t = bytecode_unit(&unit, text, &host);
    t.header.engine_build_id = *b"another-build-id";
    t.sections[0].1 = vec![0xee; 40];
    let bytes = t.encode();
    match bunit::open(&bytes, &host) {
        Opened::Source {
            source,
            flags,
            verdict,
        } => {
            assert_eq!(source, text);
            assert_eq!(flags, unit_flags::STRICT);
            assert_eq!(verdict, Verdict::BuildId);
        }
        other => panic!("{other:?}"),
    }
}

/// A source section that is not UTF-8 is a load error on every path that uses it.
#[test]
fn a_source_section_that_is_not_utf8_is_a_load_error() {
    let host = test_host();
    let unit = compiled(TEXT);
    for build in [host.engine_build_id, *b"another-build-id"] {
        let mut t = bytecode_unit(&unit, TEXT, &host);
        t.header.engine_build_id = build;
        t.sections[1].1 = vec![b'a', 0xff, b'b'];
        let bytes = t.encode();
        assert!(matches!(
            bunit::open(&bytes, &host),
            Opened::LoadError(OpenError::SourceUtf8)
        ));
    }
}

/// `fits_text` (`ep9 --unit u f.js`): the same text and flags, or a sloppy request of a unit
/// that a directive made strict.
#[test]
fn fits_text_is_the_hit_rule() {
    let unit = compiled(TEXT);
    let sloppy = Request::js(Kind::Script, false, TEXT).unwrap().flags();
    let strict = Request::js(Kind::Script, true, TEXT).unwrap().flags();
    let module = Request::js(Kind::Module, true, TEXT).unwrap().flags();
    assert!(bunit::fits_text(&unit, TEXT, sloppy));
    assert!(!bunit::fits_text(&unit, TEXT, strict), "a sloppy unit");
    assert!(!bunit::fits_text(&unit, TEXT, module));
    assert!(!bunit::fits_text(&unit, &TEXT.replace('1', "2"), sloppy));
    assert!(!bunit::fits_text(&unit, &format!("{TEXT} "), sloppy));
    let directive = "'use strict';\nvar y = 2;\n";
    let unit = compiled(directive);
    assert!(bunit::fits_text(&unit, directive, sloppy));
    assert!(bunit::fits_text(&unit, directive, strict));
}

/// Eval code is never in a bytecode unit (row I9): a unit with the eval code kind is a load
/// error on this build and on another build (no SOURCE outcome with eval flags).
#[test]
fn an_eval_unit_is_a_load_error() {
    let host = test_host();
    let text = "var e = 1;\ne + 1;\n";
    let unit = ep9_frontend::compile_eval(
        text,
        &ep9_bytecode::EvalContext::default(),
        ep9_frontend::CompileOptions::default(),
    )
    .expect("compiles");
    assert_eq!(unit.header.code_kind, ep9_bytecode::CodeKind::Eval);
    for build in [host.engine_build_id, *b"another-build-id"] {
        let mut t = bytecode_unit(&unit, text, &host);
        t.header.engine_build_id = build;
        let bytes = t.encode();
        let opened = bunit::open(&bytes, &host);
        assert!(
            matches!(opened, Opened::LoadError(OpenError::EvalCode)),
            "{opened:?}"
        );
    }
}

/// `open` never panics on a cut unit and gives a load error for each length below the whole.
#[test]
fn every_prefix_is_a_load_error() {
    let host = test_host();
    let unit = compiled(TEXT);
    let bytes = bytecode_unit(&unit, TEXT, &host).encode();
    for n in 0..bytes.len() {
        let opened = bunit::open(&bytes[..n], &host);
        assert_eq!(opened.outcome_name(), "load-error", "length {n}");
    }
}
