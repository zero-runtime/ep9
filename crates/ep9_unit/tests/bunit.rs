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

/// A unit above the size from which on `open` hashes it on a second thread (`check::with_parts`)
/// gives what a small one gives: the unit, and for a damaged one the load error of the first step
/// that fails, also when the bytes behind the bad hash do not decode.
#[test]
fn a_big_unit_opens_as_a_small_one() {
    let host = test_host();
    let big = format!("{TEXT}// {}\n", "x".repeat(400 << 10));
    for text in [TEXT, &big] {
        let unit = compiled(text);
        let good = bytecode_unit(&unit, text, &host);
        let bytes = good.encode();
        assert_eq!(bytes.len() > 256 << 10, text.len() > TEXT.len());
        let Opened::Load(u) = bunit::open(&bytes, &host) else {
            panic!("load");
        };
        assert_same_unit(&u, &unit);
        // Damage with the old hash: one bit in the header, the table, each section and the last
        // byte. `verdict` hashes first, and `open` gives its answer.
        let code = HEADER_SIZE + 2 * SECTION_ENTRY_SIZE;
        let code_end = code + good.sections[0].1.len();
        let ends = [0, 9, 17, 30, 45, 80, 200, HEADER_SIZE + 9, HEADER_SIZE + 40];
        let inside = (0..64).map(|i| code + i * (code_end - code) / 64);
        let source = [
            code_end + 8,
            bytes.len() / 2 + code_end / 2,
            bytes.len() - 1,
        ];
        for at in ends.into_iter().chain(inside).chain(source) {
            let mut bad = bytes.clone();
            bad[at] ^= 0x10;
            let Verdict::LoadError(want) = verdict(&bad, &host) else {
                panic!("byte {at}: no load error");
            };
            match bunit::open(&bad, &host) {
                Opened::LoadError(OpenError::Check(e)) => assert_eq!(e, want, "byte {at}"),
                other => panic!("byte {at}: {}", other.outcome_name()),
            }
        }
        for n in [0, 31, HEADER_SIZE, code, code_end, bytes.len() - 1] {
            assert!(matches!(
                bunit::open(&bytes[..n], &host),
                Opened::LoadError(OpenError::Check(_))
            ));
        }
        // Damage with a new hash: the later steps find it.
        let mut t = bytecode_unit(&unit, text, &host);
        t.sections[1].1[3] ^= 1;
        assert!(matches!(
            bunit::open(&t.encode(), &host),
            Opened::LoadError(OpenError::Disagree("source hash"))
        ));
        let mut t = bytecode_unit(&unit, text, &host);
        t.header.engine_build_id = *b"another-build-id";
        assert_eq!(bunit::open(&t.encode(), &host).outcome_name(), "source");
    }
}

/// `fits_text` (`ep9 --unit u f.js`): the same text and flags, or a sloppy request of a unit
/// that a directive made strict.
#[test]
fn fits_text_takes_the_text_and_flags_of_the_unit() {
    let unit = compiled(TEXT);
    let sloppy = Request::js(Kind::Script, false, TEXT).unwrap().flags();
    let strict = Request::js(Kind::Script, true, TEXT).unwrap().flags();
    let module = Request::js(Kind::Module, true, TEXT).unwrap().flags();
    assert!(bunit::fits_text(&unit, TEXT, sloppy));
    assert!(!bunit::fits_text(&unit, TEXT, strict), "a sloppy unit");
    assert!(!bunit::fits_text(&unit, TEXT, module));
    assert!(!bunit::fits_text(&unit, &TEXT.replace('1', "2"), sloppy));
    assert!(!bunit::fits_text(&unit, &format!("{TEXT} "), sloppy));
    // A unit with no source inside has the hash of its text only.
    let mut bare = unit.clone().into_inner();
    bare.source = None;
    let bare = ep9_bytecode::verify(bare).expect("verifies");
    assert!(bunit::fits_text(&bare, TEXT, sloppy));
    assert!(!bunit::fits_text(&bare, &TEXT.replace('1', "2"), sloppy));
    assert!(!bunit::fits_text(&bare, &format!("{TEXT} "), sloppy));
    let directive = "'use strict';\nvar y = 2;\n";
    let unit = compiled(directive);
    assert!(bunit::fits_text(&unit, directive, sloppy));
    assert!(bunit::fits_text(&unit, directive, strict));
}

/// A strict unit serves a sloppy run only when the text itself is strict: a unit file does not say
/// whether a directive or `ep9c --strict` made it strict. The front end is the judge of each text.
#[test]
fn a_strict_unit_serves_a_sloppy_run_by_its_directive_only() {
    let fits = |text: &str| {
        let strict = Request::js(Kind::Script, true, text).unwrap();
        let unit = compile(&strict).unwrap_or_else(|| panic!("compiles: {text:?}"));
        assert!(unit.header.strict, "{text:?}");
        assert!(bunit::fits_text(&unit, text, strict.flags()), "{text:?}");
        bunit::fits_text(&unit, text, script(text).flags())
    };
    let by_text = |text: &str| compiled(text).header.strict;
    for text in [
        "'use strict';",
        "\"use strict\"",
        "'use strict'\nvar x = 1;",
        "'use strict'\r\nvar x = 1;",
        "'use strict'\u{2028}var x = 1;",
        "\u{feff} \t\u{a0}'use strict' ; var x = 1;",
        "#!/usr/bin/env ep9 'x'\n'use strict';",
        "// 'a'\n/* b\n */ 'use strict' /* c */ // d\nvar x = 1;",
        "'use strict' /* a\n */ var x = 1;",
        "'other'; \"it's\"\n'a\\'b\\\\'\n'use strict'\nvar x = 1;",
        "'use strict'\ninner(); function inner() {}",
        "'use strict'\ninstanceof_();function instanceof_() {}",
        "'use strict'\n!function () {}();",
        "'use strict'\n{ var x = 1; }",
        "'use strict'\n'x' + 1;",
    ] {
        assert!(by_text(text), "{text:?}");
        assert!(fits(text), "{text:?}");
    }
    for text in [
        "",
        "var x = 1;",
        "var x = 1; 'use strict';",
        "('use strict');",
        "; 'use strict';",
        "`use strict`;",
        "'use\\x20strict';",
        "'use \\\nstrict';",
        "'use strict ';",
        "'use strict' + 1;",
        "'use strict', 1;",
        "'use strict'.length;",
        "'use strict'\n.length;",
        "'use strict'\n+ 1;",
        "'use strict'\n/ 2;",
        "'use strict' // a\n/* b */ [0];",
        "'use strict'\n(0, function () {});",
        "'use strict'\n`x`;",
        "'use strict'\n? 1 : 2;",
        "'use strict'\n!= 1;",
        "'use strict'\n== 1;",
        "'use strict'\nin {};",
        "'use strict'\ninstanceof Object;",
        "'a' + 'b'; 'use strict';",
        "function f() { 'use strict'; return this; }",
        "// 'use strict';\nvar x = 1;",
    ] {
        assert!(!by_text(text), "{text:?}");
        assert!(!fits(text), "{text:?}");
    }
    // Not sure, so a compile: the text is strict, but the scan says no.
    for text in ["'use strict'\n++x;", "'use strict'\n--x;"] {
        assert!(by_text(text) && !fits(text), "{text:?}");
    }
}

/// The module cells and the scope of a module unit are checked before the VM uses them (H25, D6
/// rule 2): a unit made with right hashes and a cell out of range is a load error, not a panic.
#[test]
fn module_records_out_of_range_are_a_load_error() {
    use ep9_bytecode::{CompiledUnit, ImportName};
    const TEXT: &str = "import d, { a } from 'm';\nimport * as ns from 'n';\nexport { ns, a };\n\
                        export let x = 1, y = 2;\nexport { x as z };\nexport default () => d;\n";
    let host = test_host();
    let module = |text: &str| {
        let request = Request::js(Kind::Module, true, text).unwrap();
        compile(&request).expect("compiles")
    };
    let open_changed = |text: &str, change: &dyn Fn(&mut CompiledUnit)| {
        let unit = module(text);
        let mut inner: CompiledUnit = (*unit).clone();
        inner.header.engine_build_id = host.engine_build_id;
        change(&mut inner);
        ep9_bytecode::verify_ref(&inner).expect("the verifier takes it");
        inner.source = None;
        let mut t = bytecode_unit(&unit, text, &host);
        t.sections[0].1 = inner.to_bytes();
        match bunit::open(&t.encode(), &host) {
            Opened::LoadError(e) => e.to_string(),
            other => other.outcome_name().to_string(),
        }
    };
    let no_scope = |u: &mut CompiledUnit| u.scopes.clear();
    let e = open_changed("export {};\n", &no_scope);
    assert!(e.contains("the module has no scope"), "{e}");

    let unit = module(TEXT);
    let records = unit.module_records.as_ref().expect("a module");
    let cells: Vec<i32> = records.import_entries.iter().map(|e| e.cell).collect();
    assert_eq!(cells, [-1, -2, -3]);
    let mut cells: Vec<i32> = (records.local_export_entries.iter().map(|e| e.cell)).collect();
    cells.sort_unstable();
    assert_eq!(cells, [-3, 1, 1, 2, 3], "ns, x, z, y, default");
    let open_with = |change: &dyn Fn(&mut CompiledUnit)| open_changed(TEXT, change);
    assert_eq!(open_with(&|_| {}), "load");
    let import = |i: usize, cell: i32| {
        open_with(&|u| u.module_records.as_mut().unwrap().import_entries[i].cell = cell)
    };
    let export = |i: usize, cell: i32| {
        open_with(&|u| u.module_records.as_mut().unwrap().local_export_entries[i].cell = cell)
    };
    let ns = (records.import_entries.iter()).position(|e| e.import_name == ImportName::Namespace);
    for i in [0, ns.expect("the namespace import")] {
        for cell in [1, 5, -4, i32::MAX, i32::MIN] {
            let e = import(i, cell);
            assert!(
                e.contains("the cell of an import is out of range"),
                "{cell}: {e}"
            );
        }
    }
    // 5 export entries, so 5 cells at most.
    for cell in [6, -4, i32::MAX, i32::MIN] {
        let e = export(0, cell);
        assert!(
            e.contains("the cell of an export is out of range"),
            "{cell}: {e}"
        );
    }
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
