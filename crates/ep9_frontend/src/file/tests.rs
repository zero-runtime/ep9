//! Tests of the lazy units of files: each function has the bytes of the eager unit, also behind the
//! rules that eval code does not have (`scope/resolve.rs` T2).
//!
//! ```text
//! cargo test -p ep9_frontend --release --locked --lib file:: -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use ep9_bytecode::{CompiledUnit, EvalContext, FunctionId, FunctionRequest, SlotNames, is_stub};

use super::*;
use crate::PRESCAN_CAP;
use crate::one::tests::{Seen, check_corpus_as, check_units};
use crate::prescan;
use crate::recognize::Code;
use crate::{compile_one, lazy_unit_matches};

const SCRIPTS: [FileKind; 2] = [FileKind::Script, FileKind::CompletionScript];
const MODULE: [FileKind; 1] = [FileKind::Module];

fn eager(text: &str, kind: FileKind) -> Result<VerifiedUnit, crate::CodegenError> {
    kind.eager(text)
}

/// The oracle on one file. `None`: no lazy unit, or no valid text.
fn check(text: &str, kind: FileKind) -> Option<Seen> {
    let lazy = compile_file_lazy(text, kind, LazyMode::Force)?;
    Some(match eager(text, kind) {
        Ok(eager) => {
            let mut seen = check_units(text, lazy.clone(), &eager, EvalContext::default());
            // Q7: the unit for a function that does not compile alone.
            let whole = whole(&lazy).expect("a whole unit");
            if let Err(e) = same_but_function_0(&whole, &eager) {
                seen.wrong.get_or_insert(format!("the whole unit: {e}"));
            }
            seen
        }
        Err(e) => Seen {
            wrong: Some(format!("a lazy unit of a text with an error: {e}")),
            ..Seen::default()
        },
    })
}

/// The same functions, but for the code of function 0.
fn same_but_function_0(a: &CompiledUnit, b: &CompiledUnit) -> Result<(), String> {
    if a.scopes.len() != b.scopes.len() || a.functions.len() != b.functions.len() {
        return Err("other tables".into());
    }
    for (i, (f, g)) in a.functions.iter().zip(&b.functions).enumerate().skip(1) {
        let name =
            |u: &CompiledUnit, f: &ep9_bytecode::Function| f.name.map(|n| u.string(n).clone());
        let same = (&f.bytecode, &f.positions, f.flags, f.parent, f.outer_scope)
            == (&g.bytecode, &g.positions, g.flags, g.parent, g.outer_scope);
        if !same || name(a, f) != name(b, g) {
            return Err(format!("function {i}"));
        }
    }
    Ok(())
}

/// Every function of `text` compiles alone, or with the code around it, as in the eager unit.
#[track_caller]
pub(crate) fn all_alone(text: &str) -> usize {
    all_alone_as(text, &SCRIPTS)
}

#[track_caller]
fn all_alone_as(text: &str, kinds: &[FileKind]) -> usize {
    let mut alone = 0;
    for &kind in kinds {
        let seen = check(text, kind).unwrap_or_else(|| panic!("no lazy unit: {text}"));
        assert_eq!(seen.wrong, None, "{kind:?} {text}");
        assert!(
            seen.refused.is_empty(),
            "{kind:?} {:?} {text}",
            seen.refused
        );
        assert_eq!(seen.eager + seen.alone, seen.functions, "{kind:?} {text}");
        alone = seen.alone;
    }
    alone
}

const WRAPPER: &str = "(function (exports, require, module, __filename, __dirname) { # \n})";

#[test]
fn functions_of_files_have_the_eager_bytes() {
    for small in [0, 40, crate::one::SMALL] {
        crate::one::SMALL_NOW.set(small);
        functions_of_files();
    }
}

fn functions_of_files() {
    for body in [
        // T2: made before, in and after the declaration, and inside such a function.
        "const f = () => a; let a = 1; const g = () => a; function h() { return a; } \
         const k = () => () => a + g; { let b = 2; const m = function () { return b; }; const n = () => b; }",
        "let a = () => a; const b = function () { return () => [a, b]; }; b;",
        "class A { m() { return A; } static s() { return () => A; } } const x = () => A; \
         const B = class C { m() { return () => C; } }; const y = () => B;",
        "for (let i = 0; i < 3; i++) { const j = i; q(() => i + j); } \
         switch (1) { case 0: let z = 1; case 1: q(() => z); }",
        "class D extends E { constructor() { const f = () => super(); f(); g(() => this); } \
         m() { return () => super.m(); } }",
        "function f(a, b = () => a, c = () => d, d = 1) { const e = () => [a, b, c, d]; return e; }",
        "const { a, b: [c] } = q; const f = async () => { await a; for await (const d of c) r(() => d); };",
        "try { q(() => 1); } catch (e) { const f = () => e; } let l; const m = () => l ??= a?.b;",
        "function f() { const x = 1; return function () { const y = () => x; const z = 2; \
         return () => () => x + z + y; }; } const later = 1; function g() { return f() + later; }",
        "var t = this; const u = () => this; const v = () => () => [this, t]; arguments; () => arguments;",
        "(function () { const p = 1; (function () { const q = 2; r(() => p + q); })(); })();",
        // L10, and the rules of `recognize/class.rs`.
        "class A { a = 1; b = () => this.a; static c = () => A; d() { return () => this.b; } } \
         class B extends A { e = super.d; f = function () { return h; } } let h = 2; \
         class C extends B { constructor(a = () => super()) { a(); q(() => this); } }",
        "class A { #a = 1; #b() { return () => 1; } get #c() { return 2; } static #d = 3; \
         e() { return () => [this.#a, () => this.#c, function () { return e; }]; } \
         f(g) { return #a in g && g.#b(() => () => 4); } h() { return function () { return A; }; } \
         constructor() { q(() => () => this, function () { return k; }); } } const k = 5;",
        "class A extends B { a = 1; constructor(b = () => super(), c = function () { return () => d; }) \
         { const e = () => { super(); return () => this.a; }; e(); } } let d;",
        "class A { static { let a = () => b; this.c = function () { return () => a; }; } \
         static d = class { e = () => () => A; static { q(() => this); } }; } const b = 1;",
        "class A { constructor() { return () => 1; } static #a() { return 2; } b() { return () => A.#a; } }",
        "class A { #a; b() { return class C { #d = () => this.#a; e(f) { return () => f.#a + this.#d; } \
         g() { return () => C; } }; } } q(() => { class D { #x; y() { return this.#x; } } return D; });",
        "class A { static #a = 1; b = class { static c(d) { return d.#a; } }; \
         static e = class { constructor() { q(() => 1); } f() { return () => A.#a; } static { A.#a; } }; \
         g() { return () => this; } }",
        // Annex B.3.2: a function of a block that is a `var` name too, or is none.
        "if (q) { function f() { return g; } function g() { return () => f; } } \
         else { function f() { return () => h; } } const h = () => [f, g]; f(); \
         { let f = 1; { function f() { return () => f; } } q(() => f); } \
         switch (q) { case 1: function k() { return f; } default: q(() => k); } q(() => k);",
        "function w(f, l = () => g) { { function f() { return f; } function g() { return l; } g(); } \
         return () => [f, g]; } const x = () => { for (const y of q) { { function y() { return () => y; } } \
         function z() { return y; } } return () => [y, z]; };",
        "function f() { return class { a = (function () { return () => () => f; })(); [q(() => g)] = 1; \
         static [q(function () { return g; })]() { return () => g; } }; let g; }",
    ] {
        assert!(all_alone(&WRAPPER.replace('#', body)) > 0, "{body}");
        let script = body.replace("arguments", "args");
        assert!(all_alone(&script) > 0, "{body}");
        assert!(all_alone(&format!("'use strict'; {script}")) > 0, "{body}");
        let block = "{ let b1 = 2; function m1() { return [b1, c1]; } const c1 = () => [m1, b1]; }";
        let strict = format!("'use strict'; {body} {block}");
        assert!(all_alone(&WRAPPER.replace('#', &strict)) > 0, "{body}");
    }
}

/// The top level of a script: its declarations are global names, and its `this` has a context.
#[test]
fn scripts_with_global_declarations() {
    crate::one::SMALL_NOW.set(0);
    for text in [
        "let a = 1; const b = 2; var c; class K {} function f() { a = 2; b; c; K; typeof a; return f; }",
        "const f = () => { a = 1; b(() => a); }; let a; f(); const g = () => this; g(() => () => this);",
        "function a() { return b; } function b() { return () => [a, b, x]; } var x = a, a;",
        // A declared global and a free name have not the same code in strict code.
        "'use strict'; var a; let b; const c = 1; function f() { a = arguments; b = c; d = e; } \
         class K { m(x = arguments[1]) { a = x; b++; ({ a, d } = x); typeof e; } } \
         var undefined; function g() { return undefined === a; }",
    ] {
        assert!(all_alone(text) > 0, "{text}");
    }
}

/// Modules: the names that live in a cell, and `import.meta`.
#[test]
fn functions_of_modules_have_the_eager_bytes() {
    for small in [0, crate::one::SMALL] {
        crate::one::SMALL_NOW.set(small);
        for text in [
            // Each kind of name, before and after its declaration, read and written.
            "import a, * as b from 'a'; import { c, d as e } from 'b'; export { c as c2, b as b2 }; \
             const f = () => [a, b, c, e, a(), b.x, typeof c, g, h, i, j, k, l]; \
             export const g = 1; export let h = 2; export var i = 3; export function j() { return () => g; } \
             export class k { m() { return () => [k, h]; } } const l = 4; \
             const o = () => { a = 1; g = 1; h = 1; i = 1; j = 1; k = 1; l = 1; h++; [h, i] = [e]; }; \
             const p = () => () => [a, b, c, e, g, h, i, j, k, l]; f(); o(); p();",
            // In scopes between them, and with a name of its own around it.
            "export let a = 1; { let b = 2; const c = () => () => a + b; { let a = 3; q(() => a); } q(() => a, c); } \
             function f(a) { return () => a; } function g() { const h = 1; return () => () => h + a; } \
             for (let i of a) { q(() => i, () => a); } q(function a() { return a; }); let d = () => d;",
            "export default function () { return () => 1; } export const a = () => import.meta.url; \
             const b = async () => { const c = await import(a()); for await (const d of c) q(() => d); }; \
             export default1; var default1; class A { static a = import.meta; b = () => import.meta; }",
            "export default class { a() { return () => this; } } const a = await q(() => a); \
             const b = () => a; export { b, b as c }; function d() { return this === undefined && b; } \
             export const e = () => () => this;",
            "export default (() => { const a = 1; return () => a; })(); (function () { const f = () => x; f(); })(); \
             let x = 1; export { x }; !function () { q(() => x); }(); q(() => { x = 2; });",
            "import { a } from 'a'; const { b, c: [d] } = a; export const { e, f: [g = () => e] } = a; \
             q(() => [b, d, e, g], function () { try { a(); } catch (e) { return () => e; } finally { e; } });",
        ] {
            let text = text.replace("export default1;", "default1;");
            assert!(all_alone_as(&text, &MODULE) > 0, "{text}");
        }
    }
}

/// In a module with many cells a request finds its names in a table (`SlotNames::cells_of`): the
/// same cells as a walk gives, also for a name with two exports and for names with one start.
#[test]
fn a_table_has_the_cells_of_a_large_module() {
    for n in [1, SlotNames::FEW / 4 - 1, SlotNames::FEW / 4, 200] {
        let each = |f: &dyn Fn(usize) -> String| (0..n).map(f).collect::<String>();
        let text = [
            "import first, * as all from 'a'; export default function () { return first(all) }\n",
            &each(&|i| format!("import {{ a as a_long_start_{i} }} from 'a';\n")),
            &each(&|i| format!("export const b_long_start_{i} = () => c_long_start_{i};\n")),
            &each(&|i| format!("export let c_long_start_{i} = a_long_start_{i};\n")),
            &each(&|i| format!("export {{ c_long_start_{i} as d{i}, c_long_start_{i} as e{i} }};\n")),
            "export function f(b_long_start_0) { return () => [b_long_start_0, a_long_start_0, all] }\n",
            "class C { m() { return class { n() { f(c_long_start_0 = first); } } } }\n",
            "function g() { try { b_long_start_0 = 1; } catch { return () => d0 + e0 + C; } }\n",
            &format!("function h() {{ return [{}]; }}\n", each(&|i| {
                format!("a_long_start_{i}, b_long_start_{i}, () => c_long_start_{i}++, ")
            })),
        ]
        .concat();
        assert!(all_alone_as(&text, &[FileKind::Module]) >= n, "{n}");
    }
}

/// L1: a file with an error, or with a form that the recognizer does not know, has no lazy unit.
#[test]
fn no_lazy_unit() {
    for text in [
        "function f() { let a; let a; }",
        "function f() { return 1 +; }",
        "function f() { with (a) b; }",
        "function f() { eval(a); }",
        "a; b;",
        "",
        "#a\nfunction f() { }",
        " #!a\nfunction f() { }",
        "#!a\u{2028}function f() { }",
        "#!function f() { }",
    ] {
        for kind in SCRIPTS {
            let lazy = compile_file_lazy(text, kind, LazyMode::Force);
            assert!(lazy.is_none(), "{kind:?} {text}");
        }
    }
}

/// The first line of a file for the shell is a comment; the quotes and brackets in it are no code.
#[test]
fn a_line_for_the_shell() {
    crate::one::SMALL_NOW.set(0);
    let code = "const a = 1; function f() { return () => a; }";
    for line in [
        "#!",
        "#!/usr/bin/env node",
        "#!/usr/bin/env -S node --a='(/*`",
    ] {
        for end in ["\n", "\r\n", "\n'use strict'; "] {
            assert_eq!(all_alone(&format!("{line}{end}{code}")), 2, "{line}");
        }
        assert_eq!(all_alone_as(&format!("{line}\nexport {code}"), &MODULE), 2);
    }
}

/// L4 and L6: how long a file is, and how much of it is in functions that the load leaves out.
#[test]
fn which_files_are_lazy() {
    let blanks = |n: usize| " ".repeat(n);
    let auto = |text: &str, kind| compile_file_lazy(text, kind, LazyMode::Auto).is_some();
    let of = |code: &str, inside: usize, outside: usize| {
        let text = code
            .replace("IN", &blanks(inside))
            .replace("OUT", &blanks(outside));
        let [a, b, c] = [
            FileKind::Script,
            FileKind::CompletionScript,
            FileKind::Module,
        ]
        .map(|kind| auto(&text, kind));
        assert!(a == b && b == c, "{code}");
        a
    };
    for code in [
        "function f() { return 1; IN } OUT",
        "const f = (a) => { IN return () => a; }; OUT",
        "class A { a() { IN } } OUT",
        "(function () { function f() { IN } OUT })();",
        "(() => { q(() => [ IN ]); })(); OUT",
    ] {
        assert!(!of(code, 0, 0) && !of(code, MIN_FILE / 2, 0), "{code}");
        assert!(of(code, MIN_FILE, 0), "{code}");
        assert!(of(code, MIN_FILE / 4, MIN_FILE), "{code}");
        assert!(!of(code, MIN_FILE / 8, MIN_FILE), "{code}");
    }
}

/// L8: the small functions of the code of the file are no stubs, but in the mode for tests.
#[test]
fn small_functions_compile_with_the_file() {
    let pad = "a".repeat(MIN_FILE);
    let text = format!(
        "const f = () => 1, o = {{ m(a) {{ return () => a; }} }}; function g() {{ return 2; }} \
         function large() {{ function h() {{ return 3; }} /* {pad} */ return h; }}"
    );
    for kind in [
        FileKind::Script,
        FileKind::CompletionScript,
        FileKind::Module,
    ] {
        let stubs = |mode| {
            let unit = compile_file_lazy(&text, kind, mode).expect("a lazy unit");
            unit.functions.iter().filter(|f| is_stub(f)).count()
        };
        assert_eq!((stubs(LazyMode::Auto), stubs(LazyMode::Force)), (1, 4));
    }
    // Nothing is left out.
    let text = "function g(a) { return a + 1; }\n".repeat(MIN_FILE / 30);
    assert!(compile_file_lazy(&text, FileKind::Script, LazyMode::Auto).is_none());
    assert!(compile_file_lazy(&text, FileKind::Script, LazyMode::Force).is_some());
}

/// L7: nested arrow functions around a large body: the compile of each one reads those in it again.
/// The body of another function is blank there.
#[test]
fn nested_arrow_functions_take_the_whole_file() {
    let body = format!("{{ {} }}", "a = b; ".repeat(4_000));
    let lazy = |open: &str, close: &str, n: usize| {
        let text = format!("q({}{body}{});", open.repeat(n), close.repeat(n));
        compile_file_lazy(&text, FileKind::Script, LazyMode::Force).is_some()
    };
    for (n, arrows, functions) in [
        (1, true, true),
        (3, true, true),
        (5, false, true),
        (60, false, false),
    ] {
        assert_eq!(lazy("() => ", "", n), arrows, "{n}");
        assert_eq!(lazy("function () { return () => ", " }", n), arrows, "{n}");
        let (first, rest) = ("function () ", "{ return function () ");
        let text = format!(
            "q({first}{}{body}{});",
            rest.repeat(n - 1),
            " }".repeat(n - 1)
        );
        let unit = compile_file_lazy(&text, FileKind::Script, LazyMode::Force);
        assert_eq!(unit.is_some(), functions, "{n}");
    }
}

/// L7: the text of other functions that is no blank in the compile of the code around them counts too:
/// parameters, computed keys, and the fields and static blocks of a class whose constructor waits. So
/// does all of a text with too many names to keep its notes.
#[test]
fn text_that_is_read_again_takes_the_whole_file() {
    let pad = format!("/*{}*/", "-".repeat(crate::one::SMALL as usize));
    let list = format!("[{}]", "a + b, ".repeat(8_000));
    let names: String = (0..20_000).map(|i| format!("n{i}, ")).collect();
    let names = format!("[{names}]");
    for (inside, before, after) in [
        (&list, "function f(a = ", ") { PAD }"),
        (&list, "{ [", "]() { PAD } }"),
        (&list, "{ get [", "]() { PAD } }"),
        (
            &list,
            "class { constructor() { PAD } static a = ",
            "; b() { PAD } }",
        ),
        (
            &list,
            "class { constructor() { PAD } static { q(",
            "); } b() { PAD } }",
        ),
        (&names, "function f() { PAD q(", "); }"),
    ] {
        let (before, after) = (before.replace("PAD", &pad), after.replace("PAD", &pad));
        for (n, lazy) in [(1, true), (6, false)] {
            let text = format!("q({}{inside}{});", before.repeat(n), after.repeat(n));
            for kind in SCRIPTS {
                let unit = compile_file_lazy(&text, kind, LazyMode::Force);
                assert_eq!(unit.is_some(), lazy, "{n} {before}..{after}");
                assert!(eager(&text, kind).is_ok(), "{n} {before}..{after}");
            }
        }
    }
}

/// `Parser::mostly_data`: much data before the functions stops the pass at its first MiB, and data
/// behind them or in one of them does not.
#[test]
fn data_stops_the_pass() {
    let code = " ".repeat(MIN_FILE);
    let item = format!("'{}', ", "x".repeat(1000));
    let stops = |form: &str, bytes: usize, mode| {
        let text = form
            .replace("CODE", &code)
            .replace("ITEMS", &item.repeat(bytes / item.len()));
        let pass = move || recognize::recognize_file(&text, Code::Script, mode).map(|_| ());
        match crate::l1::run(crate::l1::WORKER, pass).expect("a worker") {
            Ok(()) => false,
            Err(e) => {
                assert_eq!(e.why, recognize::Reason::Data, "{form}");
                true
            }
        }
    };
    let mib = 1 << 20;
    let first = "var a = [ITEMS]; function f() { CODE }";
    for (form, stop) in [
        (first, true),
        ("var a = { a: 1, b: [ITEMS] }; function f() { CODE }", true),
        ("var a = q([[], [ITEMS], []]); function f() { CODE }", true),
        (
            "(function () { var a = [ITEMS]; function f() { CODE } })();",
            true,
        ),
        (
            "(() => { var a = [ITEMS]; function f() { CODE } })();",
            true,
        ),
        (
            "q(() => 1, class { a() {} }); var a = [ITEMS]; f = () => { CODE };",
            true,
        ),
        ("function f() { CODE } var a = [ITEMS];", false),
        ("(() => { q(() => { CODE }); var a = [ITEMS]; })();", false),
        (
            "function f() { return [ITEMS]; } function g() { CODE }",
            false,
        ),
        ("const f = () => [ITEMS]; function g() { CODE }", false),
        ("class A { a() { return [ITEMS]; } b() { CODE } }", false),
    ] {
        assert_eq!(stops(form, 2 * mib, LazyMode::Auto), stop, "{form}");
    }
    assert!(!stops(first, mib / 2, LazyMode::Auto));
    assert!(!stops(first, 2 * mib, LazyMode::Force));
}

/// L5: the switch of the thread, off from the start; [`compile_file`] has the eager unit or its
/// error when there is no lazy unit.
#[test]
fn the_switch_of_a_thread() {
    let short = "function f() { return 1; }";
    let long = short.replace("1;", &format!("1; {}", " ".repeat(MIN_FILE)));
    let bad = format!("{long} let a, a;");
    let stubs = |text: &str, kind| {
        let unit = compile_file(text, kind).expect("a unit");
        let lazy = unit.functions.iter().skip(1).any(is_stub);
        assert!(lazy || *unit == *eager(text, kind).expect("a unit"));
        lazy
    };
    for (files, of_short, of_long) in [
        (None, false, false),
        (Some(LazyEval::On), false, true),
        (Some(LazyEval::Force), true, true),
        (Some(LazyEval::Off), false, false),
    ] {
        if let Some(files) = files {
            set_lazy_files(files);
        }
        for kind in [
            FileKind::Script,
            FileKind::CompletionScript,
            FileKind::Module,
        ] {
            assert_eq!(stubs(short, kind), of_short, "{files:?} {kind:?}");
            assert_eq!(stubs(&long, kind), of_long, "{files:?} {kind:?}");
            let error = |r: Result<_, crate::CodegenError>| format!("{:?}", r.expect_err("bad"));
            assert_eq!(error(compile_file(&bad, kind)), error(eager(&bad, kind)));
        }
    }
}

/// `recognize/units.rs`: the bound stays low in usual code however long it is; where it does not, the
/// scan of layer 0 decides, and over its cap a file has the RangeError of the full path (H01 B3).
#[test]
fn the_cap_of_layer_0_holds_for_files() {
    let n = PRESCAN_CAP as usize + 1000;
    let bound = |text: &str| {
        let text = text.to_owned();
        let job = move || {
            recognize::recognize_file(&text, Code::Script, LazyMode::Force).map(|r| r.facts.units)
        };
        crate::l1::run(crate::l1::WORKER, job)
            .expect("a worker")
            .expect("taken")
    };
    let low = bound("a = -b; function f() { return !a; }") + 20;
    for (start, part, end) in [
        ("", "a = -b;", ""),
        ("", "a = () => { b = c ? d : e; }; ", ""),
        (
            "",
            "function f(a = 1) { if (a) { b = [!a]; } else return; }\n",
            "",
        ),
        (
            "",
            "var a = function () { for (;;) { break; } }\n b = 1;",
            "",
        ),
        ("", "{ class A { m() { return !1; } } }\n", ""),
        ("class A { ", "m() { return !1; } static n(a = 1) {} ", "}"),
        ("a = { ", "m() { return !1; }, b: [1, { c: (2) }], ", "}"),
        ("a = [", "f(-1), g => { b = 1; }, `a`.c([]), ", "]"),
        (
            "switch (a) { ",
            "case -1: b = !c; break; case 2: { d = 1; } ",
            "}",
        ),
        (
            "function f() { ",
            "if (a) { b = 1; } while (c) { d(); } e: f(); ",
            "}",
        ),
    ] {
        let text = [start, &part.repeat(n), end].concat();
        let (units, estimate) = (
            bound(&text),
            prescan::estimate(text.as_bytes(), false).depth,
        );
        assert!(units <= low, "{units} units: {start}{part}{end}");
        assert!(
            estimate <= units,
            "{estimate}, {units} units: {start}{part}{end}"
        );
    }
    // The bound is over the cap, the estimate is not; then both are.
    for (part, valid) in [("if (a) b()\n", true), ("if (a) break\n", false)] {
        let text = format!("function f() {{ for (;;) {{ {}}} }}", part.repeat(n));
        assert!(bound(&text) > PRESCAN_CAP, "{part}");
        for kind in SCRIPTS {
            let lazy = compile_file_lazy(&text, kind, LazyMode::Force);
            assert_eq!(lazy.is_some(), valid, "{kind:?} {part}");
            match eager(&text, kind) {
                Ok(_) => assert!(valid, "{kind:?} {part}"),
                Err(crate::CodegenError::Compile(crate::CompileError::Range(_))) => {
                    assert!(!valid, "{kind:?} {part}");
                }
                Err(e) => panic!("{kind:?} {part}: {e}"),
            }
        }
    }
}

/// N4 of `recognize/kept.rs`: the facts of a file stay, whatever other files load after it.
#[test]
fn the_facts_of_files_stay() {
    let file = |i: usize| {
        let text = format!("function f() {{ return () => {i}; }}");
        compile_file_lazy(&text, FileKind::Script, LazyMode::Force).expect("a lazy unit")
    };
    let units: Vec<_> = (0..40).map(file).collect();
    for u in &units {
        assert!(recognize::kept::find(u).is_some());
    }
    for u in &units {
        let i = u
            .functions
            .iter()
            .skip(1)
            .position(is_stub)
            .expect("a stub")
            + 1;
        let request = FunctionRequest {
            unit: u,
            function: FunctionId(i as u32),
            context: &EvalContext::default(),
            names: &SlotNames::default(),
        };
        assert!(compile_one(&request).is_some());
        let request = FunctionRequest {
            function: FunctionId(0),
            ..request
        };
        let whole = compile_one(&request).expect("the whole unit").unit;
        assert_eq!(lazy_unit_matches(u, &whole), Ok(()));
    }
}

/// H04-Q2 on corpus files as a script, in the wrapper of CommonJS and as a module: the files that
/// `takes` of (file, form). The release run of `bytecodegen::corpus` gives each file one of the forms.
pub(crate) fn check_corpus(files: &[PathBuf], takes: impl Fn(usize, usize) -> bool) {
    let of = |form| {
        let files = files.iter().enumerate();
        let files = files.filter(|(i, _)| takes(*i, form));
        files.map(|(_, f)| f.clone()).collect::<Vec<_>>()
    };
    check_corpus_as(&of(0), "FILE scripts", |text| check(text, FileKind::Script));
    check_corpus_as(&of(1), "FILE wrappers", |text| {
        check(&WRAPPER.replacen('#', text, 1), FileKind::CompletionScript)
    });
    check_corpus_as(&of(2), "FILE modules", |text| check(text, FileKind::Module));
}

#[test]
#[ignore = "corpus run: needs third_party/test262 and the benchmarks, release"]
fn corpus_files_against_the_eager_units() {
    let files = crate::bytecodegen::corpus::corpus_files();
    let files: Vec<PathBuf> = files.into_iter().map(|f| f.0).collect();
    check_corpus(&files, |_, _| true);
}

/// Every file of `EP9_FILES` (a folder) with 4 KiB or more, in the wrapper of CommonJS or as a
/// module: the oracle, and what keeps the others from a lazy unit.
#[test]
#[ignore = "on demand: needs EP9_FILES"]
fn a_folder_of_packages() {
    let root = std::env::var("EP9_FILES").expect("EP9_FILES");
    let (mut files, mut folders) = (Vec::new(), vec![PathBuf::from(root)]);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("a folder").flatten() {
            let path = entry.path();
            let end = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if path.is_dir() {
                folders.push(path);
            } else if ["js", "cjs", "mjs"].contains(&end)
                && entry.metadata().is_ok_and(|m| m.len() >= 4096)
            {
                files.push(path);
            }
        }
    }
    files.sort();
    let wrapped = |text: &str| WRAPPER.replacen('#', &text.replacen("#!", "//", 1), 1);
    let most = std::sync::atomic::AtomicUsize::new(0);
    let why = std::sync::Mutex::new(std::collections::BTreeMap::<String, (usize, usize)>::new());
    check_corpus_as(&files, "PACKAGES", |text| {
        let common = wrapped(text);
        let (text, kind, code, what) = if eager(&common, FileKind::CompletionScript).is_ok() {
            (common, FileKind::CompletionScript, Code::Script, "CommonJS")
        } else {
            (text.to_owned(), FileKind::Module, Code::Module, "module")
        };
        let seen = check(&text, kind);
        if seen.is_some() {
            let text = text.clone();
            let job = move || {
                recognize::recognize_file(&text, code, LazyMode::Force).map(|r| r.facts.units)
            };
            let units = crate::l1::run(crate::l1::WORKER, job).expect("a worker");
            most.fetch_max(units.map_or(0, |n| n as usize), Ordering::Relaxed);
        }
        let taken = match &seen {
            Some(_) => "taken".to_owned(),
            None if eager(&text, kind).is_err() => "error".to_owned(),
            None => {
                let text = text.clone();
                let job = move || recognize::recognize(&text, code).map(|_| ());
                let r = crate::l1::run(crate::l1::WORKER, job).expect("a worker");
                r.map_or_else(|e| format!("{:?}", e.why), |()| "no function".to_owned())
            }
        };
        let taken = format!("{what} {taken}");
        let mut why = why.lock().unwrap();
        let row = why.entry(taken).or_default();
        (row.0, row.1) = (row.0 + 1, row.1 + text.len());
        seen
    });
    println!("PACKAGES most units {}", most.into_inner());
    let mut why: Vec<_> = why.into_inner().unwrap().into_iter().collect();
    why.sort_by_key(|(_, (_, bytes))| std::cmp::Reverse(*bytes));
    for (why, (files, bytes)) in why {
        println!("PACKAGES {why}: {files} files, {} KB", bytes / 1024);
    }
}
