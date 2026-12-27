//! ERR-STACK-LINES: a loaded unit builds its line table at its first stack text and keeps
//! it, and the stack text stays what the scan per frame gave (`unit.rs`
//! `LoadedUnit::line_column`, `ep9_bytecode::LineTable`).

use ep9_bytecode::{
    FunctionId, HandlerKind, Label, Register, RegisterList, UnitBuilder, UnitOptions, VerifiedUnit,
};

use super::{Asm, config, isolate, meta, on_big_stack, opts, pos, run_all, take_output, unit};
use crate::Dispatch;

/// (line, UTF-16 column) of byte `offset` by a walk over the characters: LF, CR, CRLF,
/// U+2028 and U+2029 end a line. Independent of `LineTable`.
fn walk(src: &str, offset: usize) -> (u32, u32) {
    let (mut line, mut col) = (1u32, 1u32);
    for (i, c) in src[..offset].char_indices() {
        match c {
            '\r' if src[i + 1..].starts_with('\n') => col += 1,
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                line += 1;
                col = 1;
            }
            c => col += c.len_utf16() as u32,
        }
    }
    (line, col)
}

/// `try { <call at site> } catch (e) { print(e.stack) }`.
fn try_print_stack(s: &mut Asm, ctx: Register, site: u32) {
    let (start, end, handler, done): (Label, Label, Label, Label) = (
        s.b.new_label(),
        s.b.new_label(),
        s.b.new_label(),
        s.b.new_label(),
    );
    s.b.lda_current_context().star(ctx);
    s.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
    s.b.bind(start);
    s.b.set_expression_position(site);
    s.lda_global("f");
    s.b.star(s.f).call_undefined_receiver0(s.f, s.call);
    s.b.bind(end);
    s.b.jump(done);
    s.b.bind(handler);
    let e = s.a.get(2);
    s.b.star(e);
    s.get_named(e, "stack");
    s.print_acc();
    s.b.bind(done);
}

/// Line 2 of the long source: 400 times U+00E9, U+1F600, U+4E2D (9 bytes, 4 UTF-16 units
/// each) in a comment before `new Error`, so the throw site is 3,613 bytes and 1,613 units
/// after the line start (past 2 column steps of 256 bytes).
fn long_source() -> String {
    format!(
        "function f() {{\r\n  /*{}*/ throw new Error('boom');\u{2028}}}\n\
         try {{ f(); }} catch (e) {{ print(e.stack); }}\r\
         try {{ f(); }} catch (e) {{ print(e.stack); }}\n\
         f();\n",
        "\u{e9}\u{1F600}\u{4E2D}".repeat(400)
    )
}

/// f1 throws `new Error('boom')` on line 2; the script calls it in 2 try blocks (lines 4
/// and 5), then once uncaught (line 6).
fn long_unit(src: &str, options: UnitOptions) -> VerifiedUnit {
    let p = |n: &str| pos(src, n);
    let f_end = (src.find("\u{2028}}").unwrap() + 4) as u32;
    let mut f = Asm::new(meta("f", 0, 0, p("function f"), f_end));
    let args = RegisterList::new(f.a.get(1).local_index().unwrap(), 1);
    f.b.set_statement_position(p("throw new"));
    f.lda_str("boom");
    f.b.star(args.get(0));
    f.b.set_expression_position(p("new Error"));
    f.construct_global("Error", args);
    f.b.throw();

    let mut s = Asm::script(src.len());
    let ctx = s.b.new_register();
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.sta_global("f");
    try_print_stack(&mut s, ctx, p("f(); }"));
    try_print_stack(&mut s, ctx, src.rfind("f(); }").unwrap() as u32);
    s.b.set_statement_position(p("f();\n"));
    s.lda_global("f");
    s.b.star(s.f).call_undefined_receiver0(s.f, s.call);
    s.lda_str("done");
    s.b.return_();
    let mut u = UnitBuilder::new(src, options);
    u.set_function(FunctionId(0), s.finish());
    u.set_function(FunctionId(1), f.finish());
    u.finish().unwrap()
}

fn make_long() -> VerifiedUnit {
    long_unit(&long_source(), opts())
}

#[test]
fn stack_text_of_a_far_site_on_a_long_non_ascii_line() {
    let src = long_source();
    let at = |o: usize| walk(&src, o);
    let throw = at(src.find("new Error").unwrap());
    let first = at(src.find("f(); }").unwrap());
    let second = at(src.rfind("f(); }").unwrap());
    let last = at(src.find("f();\n").unwrap());
    // By hand: line 2 has 4 + 1,600 + 9 units before `new`; the call sites start lines 4
    // (after an LS and an LF) and 5 (after a CR), at `try { ` (6 units), and line 6.
    assert_eq!(
        (throw, first, second, last),
        ((2, 1614), (4, 7), (5, 7), (6, 1))
    );
    let text = |(l, c): (u32, u32), (l2, c2): (u32, u32)| {
        format!("Error: boom\n    at f (test.js:{l}:{c})\n    at test.js:{l2}:{c2}")
    };
    // Every dispatch expansion, with and without GC stress.
    let r = run_all(make_long);
    assert_eq!(r.output, [text(throw, first), text(throw, second)]);
    let e = r.result.unwrap_err();
    assert_eq!(e.stack, Some(text(throw, last)));
    let loc = e.location.unwrap();
    assert_eq!(
        (loc.file.as_str(), loc.line, loc.column),
        ("test.js", 2, 1614)
    );
}

/// Whether the unit named `name` has built its line table.
fn built(iso: &crate::Isolate, name: &str) -> bool {
    let units = iso.rt.units.borrow();
    let u = units
        .iter()
        .find(|u| u.file == name)
        .expect("a unit of that name");
    u.lines_built()
}

#[test]
fn line_table_is_built_at_the_first_stack_text_and_kept() {
    fn quiet() -> VerifiedUnit {
        let mut s = Asm::script(0);
        s.lda_str("quiet");
        s.b.return_();
        unit("'quiet';\n", vec![s.finish()])
    }
    for &d in Dispatch::ALL {
        let mut iso = isolate(config(d, false));
        take_output();
        let r =
            iso.with_cx_checkpoint(|cx| cx.run_script(quiet(), "quiet.js").map(|v| cx.display(v)));
        assert_eq!(r.ok().as_deref(), Some("quiet"));
        assert!(!built(&iso, "quiet.js"), "no position named: no table");
        // An ASCII unit (no column steps): its first Error builds its table; the other unit,
        // which names no position, keeps none.
        let r = iso.with_cx_checkpoint(|cx| {
            cx.run_script(make_ascii(ASCII), "ascii.js")
                .map(|v| cx.display(v))
        });
        let stack = "Error: boom\n    at f (ascii.js:2:22)\n    at ascii.js:3:7";
        let again = "Error: boom\n    at f (ascii.js:2:22)\n    at ascii.js:4:7";
        assert_eq!(take_output(), [stack, again], "{}", d.name());
        let e = r.unwrap_err();
        assert_eq!(
            e.stack.as_deref(),
            Some("Error: boom\n    at f (ascii.js:2:22)\n    at ascii.js:5:1")
        );
        assert!(built(&iso, "ascii.js"));
        assert!(!built(&iso, "quiet.js"));
    }
}

pub(super) const ASCII: &str = "var x = 1;\nfunction f() { throw new Error('boom'); }\n\
    try { f(); } catch (e) { print(e.stack); }\ntry { f(); } catch (e) { print(e.stack); }\nf();\n";

/// The 2-function unit of `src`: f throws at `new Error` (line 2), the script calls it in 2
/// try blocks, then uncaught.
pub(super) fn make_ascii(src: &str) -> VerifiedUnit {
    let p = |n: &str| pos(src, n);
    let f_end = (src.find("}\n").unwrap() + 1) as u32;
    let mut f = Asm::new(meta("f", 0, 0, p("function f"), f_end));
    let args = RegisterList::new(f.a.get(1).local_index().unwrap(), 1);
    f.b.set_statement_position(p("throw new"));
    f.lda_str("boom");
    f.b.star(args.get(0));
    f.b.set_expression_position(p("new Error"));
    f.construct_global("Error", args);
    f.b.throw();
    let mut s = Asm::script(src.len());
    let ctx = s.b.new_register();
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.sta_global("f");
    try_print_stack(&mut s, ctx, p("f(); }"));
    try_print_stack(&mut s, ctx, src.rfind("f(); }").unwrap() as u32);
    s.b.set_statement_position(p("f();\n"));
    s.lda_global("f");
    s.b.star(s.f).call_undefined_receiver0(s.f, s.call);
    s.lda_str("done");
    s.b.return_();
    unit(src, vec![s.finish(), f.finish()])
}

#[test]
fn a_unit_without_source_names_its_file_only_and_builds_no_table() {
    fn make() -> VerifiedUnit {
        let options = UnitOptions {
            embed_source: false,
            ..opts()
        };
        long_unit(&long_source(), options)
    }
    let r = run_all(make);
    let text = "Error: boom\n    at f (test.js)\n    at test.js";
    assert_eq!(r.output, [text, text]);
    let e = r.result.unwrap_err();
    assert_eq!(e.stack.as_deref(), Some(text));
    let mut iso = isolate(config(Dispatch::ALL[0], false));
    take_output();
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(make(), "nosrc.js").map(|v| cx.display(v)));
    assert!(r.is_err());
    take_output();
    assert!(!built(&iso, "nosrc.js"));
}

/// The Codex review of ERR-STACK-LINES: a unit can be almost all line breaks (an eval of a
/// long run of LF), and each unit keeps its table until the isolate drops. 64 units, each
/// 64 KiB of LF (and k more) before the ASCII program, each make 3 stack texts: every text is
/// right, and the 64 tables keep 8 bytes per 256 source bytes, at most 132,096 bytes in all
/// (a table of every line start: about 16 MiB).
#[test]
fn units_of_line_breaks_keep_small_line_tables() {
    const UNITS: usize = 64;
    const LF: usize = 64 << 10;
    let name = |k: usize| format!("lf{k}.js");
    let source = |k: usize| format!("{}{ASCII}", "\n".repeat(LF + k));
    // The 2 printed stack texts and the uncaught one of each unit, by `walk`.
    let (mut printed, mut uncaught) = (Vec::new(), Vec::new());
    for k in 0..UNITS {
        let src = source(k);
        let at = |o: usize| walk(&src, o);
        let (l, c) = at(src.find("new Error").unwrap());
        let text = |(l2, c2): (u32, u32)| {
            let n = name(k);
            format!("Error: boom\n    at f ({n}:{l}:{c})\n    at {n}:{l2}:{c2}")
        };
        printed.push(text(at(src.find("f(); }").unwrap())));
        printed.push(text(at(src.rfind("f(); }").unwrap())));
        uncaught.push(Some(text(at(src.find("f();\n").unwrap()))));
    }
    assert_eq!(
        printed[0],
        format!(
            "Error: boom\n    at f (lf0.js:{}:22)\n    at lf0.js:{}:7",
            LF + 2,
            LF + 3
        )
    );
    // Every dispatch expansion, with and without GC stress.
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let (output, stacks, built, bytes) = on_big_stack(move || {
                let mut iso = isolate(config(d, stress));
                take_output();
                let mut stacks = Vec::new();
                for k in 0..UNITS {
                    let r = iso.with_cx_checkpoint(|cx| {
                        cx.run_script(make_ascii(&source(k)), &name(k))
                            .map(|v| cx.display(v))
                    });
                    stacks.push(r.unwrap_err().stack);
                }
                let output = take_output();
                let units = iso.rt.units.borrow();
                let built = units
                    .iter()
                    .filter(|u| u.file.starts_with("lf"))
                    .filter(|u| u.lines_built())
                    .count();
                let bytes: usize = units.iter().map(|u| u.line_table_bytes()).sum();
                (output, stacks, built, bytes)
            });
            let label = format!("{} stress={stress}", d.name());
            assert_eq!(output, printed, "{label}");
            assert_eq!(stacks, uncaught, "{label}");
            assert_eq!(built, UNITS, "{label}");
            // Marks at 0, 256, ..., 65,536 in each unit: 257 of 8 bytes. The bound of the
            // review fix: 8 x (65,536 / 256 + 2) bytes per unit.
            assert!(
                bytes <= UNITS * 8 * (LF / 256 + 2),
                "{label}: {bytes} bytes"
            );
            assert_eq!(bytes, UNITS * 8 * (LF / 256 + 1), "{label}");
        }
    }
}
