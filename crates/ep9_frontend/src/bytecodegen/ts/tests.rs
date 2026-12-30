//! Tests of the lowering: the text of the unit, the errors, the header, the depth. What a program
//! prints is tested against node in `ep9_rt/tests/typescript.rs`.

use ep9_bytecode::{TsFlags, disassemble};

use super::random::difference;
use super::{
    check_typescript, compile_typescript, compile_typescript_script_with_completion,
    compile_typescript_wrapper,
};
use crate::forms::FORMS;
use crate::{
    CodegenError, CompileError, CompileOptions, Goal, SourceOpts, Strictness, check_early_errors,
    compile, compile_script_with_completion,
};

fn error(source: &str, goal: Goal) -> String {
    match check_typescript(source, goal) {
        Ok(text) => panic!("{source:?} compiles: {text:?}"),
        Err(error) => error.to_string(),
    }
}

/// The text of node 24.22.1: `stripTypeScriptTypes(source, { mode: "strip" })`. In two rows node's
/// text is another program, so ours has one more byte: the line break in `async <T>` + `(x) =>`, and
/// the field `a = 1` in front of `declare b` + `[c] = 2`.
fn texts(goal: Goal, list: &[(&str, &str)]) {
    for (source, want) in list {
        let text =
            check_typescript(source, goal).unwrap_or_else(|error| panic!("{source:?}: {error}"));
        assert_eq!(&*text, *want, "{source:?}");
        assert_eq!(text.len(), source.len(), "{source:?}");
    }
}

#[test]
fn the_text_of_a_script_is_that_of_node() {
    texts(Goal::Script, NODE_SCRIPTS);
}

#[test]
fn the_text_of_a_module_is_that_of_node() {
    texts(Goal::Module, NODE_MODULES);
}

/// The unit of a TypeScript text is the unit of its text without types.
#[test]
fn the_unit_is_that_of_the_text_without_types() {
    let options = CompileOptions::default();
    for (goal, list) in [(Goal::Script, NODE_SCRIPTS), (Goal::Module, NODE_MODULES)] {
        let opts = match goal {
            Goal::Script => SourceOpts::script(Strictness::Sloppy),
            Goal::Module => SourceOpts::module(),
        };
        for (source, text) in list {
            let typed = compile_typescript(source, goal, TsFlags::DEFAULT, options)
                .unwrap_or_else(|error| panic!("{source:?}: {error}"));
            let mut typed = typed.into_inner();
            assert_eq!(typed.header.typescript.take(), Some(TsFlags::DEFAULT));
            let plain = compile(text, opts, options)
                .unwrap_or_else(|error| panic!("{text:?}: {error}"))
                .into_inner();
            assert_eq!(plain.header.typescript, None);
            if let Some(what) = difference(&typed, &plain) {
                panic!("{source:?}: {what}");
            }
        }
    }
}

/// A string after an erased statement is a directive, as in the text without types.
#[test]
fn directives_after_a_type() {
    for (source, ok) in [
        ("type A = 1; 'use strict'; var public;", false),
        (
            "type A = 1; 'other'\ninterface I {}\n'use strict'; var public;",
            false,
        ),
        (
            "function f() { type A = 1; 'use strict'; var public; }",
            false,
        ),
        ("type A = 1; ('use strict'); var public;", true),
        ("type A = 1; 'use strict' + 1; var public;", true),
        ("a; type A = 1; 'use strict'; var public;", true),
        ("'other'; type A = 1; 'use strict'; var public;", false),
        // The type stands at the string.
        ("'use strict' as string; var public;", false),
        ("<string>'use strict'; var public;", false),
        ("'use strict'!; var public;", false),
        ("'use strict' satisfies string\nvar public;", false),
        (
            "'other' as any; 'use strict' as any as string; var public;",
            false,
        ),
        (
            "function f() { 'use strict' as string; var public; }",
            false,
        ),
        (
            "var f = () => { 'use strict' as string; var public; }",
            false,
        ),
        (
            "class A { m() { 'use strict' as string; } } var public;",
            true,
        ),
        ("('use strict' as string); var public;", true),
        ("('use strict') as string; var public;", true),
        ("'use strict' as string, 1; var public;", true),
        ("'use strict'.length as any; var public;", true),
        ("; 'use strict' as string; var public;", true),
        ("{ 'use strict' as string; var public; }", true),
        (
            "namespace N { 'use strict' as string; a() } var public;",
            true,
        ),
        ("namespace N { 'use strict'; a(); var public }", false),
        (
            "namespace N { 'use strict' as string; a(); var public }",
            false,
        ),
        (
            "namespace N { type A = 1; 'use strict'; a(); var public }",
            false,
        ),
        // The error of JavaScript for a function with such parameters.
        ("function f(a: any = 1) { 'use strict' as string; }", false),
        (
            "function f({ a }: any) { type A = 1; 'use strict'; }",
            false,
        ),
        ("function f(a?: any) { 'use strict' as string; }", true),
    ] {
        let checked = check_typescript(source, Goal::Script);
        assert_eq!(checked.is_ok(), ok, "{source:?}");
        let again = check_typescript(&source.replace("type A = 1;", ""), Goal::Script);
        assert_eq!(again.is_ok(), ok, "{source:?}");
        // The text of the unit is the same program.
        if !source.contains("namespace") && ok {
            let text = checked.expect("no error");
            let js = SourceOpts::script(Strictness::Sloppy);
            check_early_errors(&text, js).unwrap_or_else(|error| panic!("{source:?}: {error}"));
        }
    }
}

/// A type in front of `{`, `function` and the like, or with a line after `return`: white space alone
/// would be another program.
#[test]
fn a_type_in_front_can_be_an_operator() {
    let list = [
        ("(x) => <T<U>>{ a: x }", "(x) => 0?0:  { a: x }"),
        ("(x) => <T>{ a: x }", "(x) => 0||{ a: x }"),
        ("x=><A><B>{}", "x=>0?0:  {}"),
        ("async () => <\nT>{}", "async () => 0\n||{}"),
        ("() => <T>/* a */ {}.a", "() => 0?0:       {}.a"),
        // The space in front has room too.
        ("x => <\u{E9}>{}", "x =>0||\u{A0}{}"),
        ("x => <\n\u{65E5}T\n>{}", "x =>0?\n0\u{2002}\n:{}"),
        ("x=><\u{E9}>{}", "x=> \u{A0} {}"),
        ("() => <T>/* { */ a", "() =>            a"),
        ("() => <T>[{}]", "() =>    [{}]"),
        ("() => <any>function () {}", "() =>      function () {}"),
        ("<any>{ a: 1 }.a", "0,   { a: 1 }.a"),
        ("<any>function () {}", "0,   function () {}"),
        ("<any>class {}", "0,   class {}"),
        (
            "<\u{E9}>async function () {}",
            "0,\u{A0}async function () {}",
        ),
        ("<any>let[0]", "0,   let[0]"),
        ("<any>functions()", "     functions()"),
        ("<any>[{}]", "     [{}]"),
        ("a(<any>{})", "a(     {})"),
        ("if (a) b; else<any>{}.x", "if (a) b; else 0,  {}.x"),
        ("a; type A = 1; <any>{}", "a;             0,   {}"),
        (
            "function f() { return<any>\n1 }",
            "function f() { return 0,  \n1 }",
        ),
        (
            "function f() { return <T>/*a*/\n(b) => b }",
            "function f() { return 0,      \n(b) => b }",
        ),
        (
            "function f() { throw <\u{E9}>\n1 }",
            "function f() { throw 0,\u{A0}\n1 }",
        ),
        (
            "function* f() { yield <any>\n1 }",
            "function* f() { yield 0?0: \n1 }",
        ),
        (
            "function* f() { yield <T>\n1 }",
            "function* f() { yield 0||\n1 }",
        ),
        (
            "function* f() { yield <T,>\n(a) => a }",
            "function* f() { yield 0?0:\n(a) => a }",
        ),
        (
            "function* f() { yield <T>/*a*/\n(a) => a }",
            "function* f() { yield 0?0:    \n(a) => a }",
        ),
    ];
    texts(Goal::Script, &list);
    let js = SourceOpts::script(Strictness::Sloppy);
    for (_, text) in list {
        check_early_errors(text, js).unwrap_or_else(|error| panic!("{text:?}: {error}"));
        let again = check_typescript(text, Goal::Script).expect("no types");
        assert_eq!(&*again, text);
    }
}

/// Two constructors are an early error in both field modes. The stores of `[[Set]]` fields go into one.
#[test]
fn two_constructors_are_an_error() {
    let constructors = [
        "",
        "constructor() {}",
        "constructor() { super() }",
        "constructor(a = 1) { a; a; a; super() }",
        "constructor(public b: 1) { a; super(b) }",
        "constructor(public b = 1) { if (b) super(); else super(1) }",
        "constructor(public b = super()) {}",
        "constructor(b?: 1);",
    ];
    for fields in [
        "",
        "x = 1;",
        "[k()] = 1;",
        "x = eval('1');",
        "#p = 1; x = this.#p;",
    ] {
        for first in constructors {
            for second in constructors {
                for extends in ["", "extends B"] {
                    if extends.is_empty() && (first.contains("super") || second.contains("super")) {
                        continue;
                    }
                    let source = format!("class A {extends} {{ {fields} {first} {second} }}");
                    let bodies = [first, second].iter().filter(|it| it.contains('{')).count();
                    for define in [true, false] {
                        let flags = TsFlags {
                            use_define_for_class_fields: define,
                            ..TsFlags::DEFAULT
                        };
                        let options = CompileOptions::default();
                        let unit = compile_typescript(&source, Goal::Script, flags, options);
                        match (bodies, unit) {
                            (0 | 1, Ok(_)) => {}
                            (2, Err(error)) => {
                                let error = error.to_string();
                                assert!(
                                    error.contains("only have one constructor"),
                                    "{source}: {error}"
                                );
                            }
                            (_, unit) => panic!("{source}: {:?}", unit.err()),
                        }
                    }
                }
            }
        }
    }
}

/// A decorator is refused before anything reads the text around it.
#[test]
fn a_decorator_is_an_error_at_each_place() {
    for name in [
        "d",
        "\u{E9}",
        "\u{65E5}\u{672C}.a",
        "\u{20BB7}(1)",
        "(\u{E9} as any)",
        "a<\u{E9}>()",
    ] {
        for place in [
            "@ class A {}",
            "@ abstract class A {}",
            "@ /*\u{E9}*/ abstract class A<T> extends B<T> implements C {}",
            "a = @ class {}",
            "class A { @ public x = 1 }",
            "class A { @\u{3000}public static x: 1 = 1 }",
            "class A { @ x }",
            "class A { @ @ readonly ['x']: 1 = 1 }",
            "class A { a = 1; @ private static async *m<T>(): any {} }",
            "class A { @ override get a() { return 1 } }",
            "class A { @ protected set a(v: 1) {} }",
            "class A { @ public accessor a = 1 }",
            "class A { @ declare a: 1 }",
            "abstract class A { @ protected abstract m(): void }",
            "class A { constructor(@ public a: 1) {} }",
            "class A { constructor(@ a: 1) {} }",
            "class A { m(@ a: 1) {} }",
            // Of a method with no body: see `a_decorator_in_a_signature_is_an_error_of_the_parser`.
            "class A { constructor(@ a: 1); constructor(a) {} }",
            "declare class A { m(@ ...a: 1[]): void }",
            "class A { m() { return class { @ public b = 1 } } }",
        ] {
            let source = place.replace('@', &format!("@{name}"));
            for goal in [Goal::Script, Goal::Module] {
                let error = error(&source, goal);
                assert!(error.contains("SyntaxError"), "{source:?}: {error}");
            }
        }
    }
    let at = |source| error(source, Goal::Module);
    let text = "SyntaxError: Decorators are not supported yet: ep9 cannot run this file without a build step";
    assert_eq!(
        at("class C { @\u{E9} public x = 1 }"),
        format!("1:11: {text}")
    );
    assert_eq!(
        at("export default @\u{E9} abstract class {}"),
        format!("1:16: {text}")
    );
    // The first one in the text.
    assert_eq!(
        at("class C { constructor(a: 1, @d b: 1) {} @d m() {} }"),
        format!("1:29: {text}")
    );
    assert_eq!(
        at("class C { m(@d ...a: 1[]) {} @d static b = 1 }"),
        format!("1:13: {text}")
    );
}

/// The parser refuses a decorator on a parameter of a method with no body (since oxc 0.165; tsc:
/// TS1206). Its errors come before the lowering, so this one also comes before a decorator that
/// stands earlier in the text.
#[test]
fn a_decorator_in_a_signature_is_an_error_of_the_parser() {
    for (source, column) in [
        ("class C { m(@d a: 1): void; m(a) {} }", 13),
        ("class C { constructor(@d a: 1); constructor(a) {} }", 23),
        ("abstract class C { abstract m(@d a: 1): void }", 31),
        ("declare class C { m(@d a: 1): void }", 21),
        ("declare class C { m(@d ...a: 1[]): void }", 21),
        ("declare class C { constructor(@d a: 1) }", 31),
        ("declare class C { set a(@d v: 1) }", 25),
        ("declare namespace N { class C { m(@d a: 1): void } }", 35),
        ("declare global { class C { m(@d a: 1): void } }", 30),
        // After another one.
        ("class C { @a x = 1; m(@d a: 1): void; m(a) {} }", 23),
        ("@a class C { m(@d a: 1): void; m(a) {} }", 16),
    ] {
        for goal in [Goal::Script, Goal::Module] {
            assert_eq!(
                error(source, goal),
                format!("1:{column}: SyntaxError: Decorators are not valid here."),
                "{source:?}"
            );
        }
    }
    // On a class or a member that goes away, a decorator goes with it.
    for source in ["@d declare class A {}", "declare class A { @d a: 1 }"] {
        check_typescript(source, Goal::Module).expect(source);
    }
}

#[test]
fn the_header_has_the_flags() {
    for bits in 0..8 {
        let flags = TsFlags {
            use_define_for_class_fields: bits & 1 != 0,
            experimental_decorators: bits & 2 != 0,
            emit_decorator_metadata: bits & 4 != 0,
        };
        let options = CompileOptions::default();
        for source in ["1", "let a: number = 1; class A { b = a }"] {
            let unit = compile_typescript(source, Goal::Script, flags, options).expect("compiles");
            assert_eq!(unit.unit().header.typescript, Some(flags));
            let unit = compile_typescript_wrapper(source, flags).expect("compiles");
            assert_eq!(unit.unit().header.typescript, Some(flags));
        }
    }
}

#[test]
fn errors_have_the_position_of_the_file() {
    for (source, goal, want) in [
        (
            "interface A {\n a: 1 }\n  let x: 1 = 1; let x: 2;",
            Goal::Script,
            "3:7: SyntaxError: Identifier 'x' has already been declared",
        ),
        (
            "type T = 1;\n@dec class A {}",
            Goal::Script,
            "2:1: SyntaxError: Decorators are not supported yet: ep9 cannot run this file without a build step",
        ),
        (
            "class A { @dec m() {} }",
            Goal::Module,
            "1:11: SyntaxError: Decorators are not supported yet: ep9 cannot run this file without a build step",
        ),
        (
            "let a: 1; import b from 'b';",
            Goal::Script,
            "1:11: SyntaxError: Cannot use import statement outside a module",
        ),
        (
            "let a: 1; export { a };",
            Goal::Script,
            "1:11: SyntaxError: Unexpected token 'export'",
        ),
        (
            "let a: = 1",
            Goal::Script,
            "1:8: SyntaxError: Unexpected token '='",
        ),
        (
            "namespace N { export { a } }",
            Goal::Script,
            "1:15: SyntaxError: ESM-style module declarations are not permitted in a namespace",
        ),
        (
            "function f(public a) {}",
            Goal::Script,
            "1:12: SyntaxError: 'public' modifier cannot appear on a parameter.",
        ),
    ] {
        assert_eq!(error(source, goal), want, "{source:?}");
    }
}

/// These texts are errors: the kind of the message is not the point.
#[test]
fn errors_of_javascript_stay() {
    for source in [
        "let a: number = 1; const a = 2;",
        "function f(a: 1, a: 2) { 'use strict'; }",
        "class A { #a: 1; #a: 2 }",
        "class A { m() { this.#b as any } }",
        "break",
        "return 1",
        "(a as any)++ = 1",
        "(a + b as any) = 1",
        "for (let x: 1 = 1 of []) ;",
        "namespace N { return 1 }",
        "namespace N { await 1 }",
        "with (a) { enum E { #a } }",
        "class A { constructor() {} constructor() {} }",
        "'use strict'; var public: 1;",
        "'use strict'; delete (a as any)",
    ] {
        assert!(
            check_typescript(source, Goal::Script).is_err(),
            "{source:?}"
        );
    }
    for source in [
        "export { T }",
        "export let a: 1; export let a: 2",
        "import { a } from 'a'; let a: 1",
    ] {
        assert!(
            check_typescript(source, Goal::Module).is_err(),
            "{source:?}"
        );
    }
}

/// A mistake in a type is no error, as in node 24. (`set a(b = 1)` is right in JavaScript.)
#[test]
fn a_mistake_in_a_type_is_no_error() {
    texts(
        Goal::Script,
        &[
            (
                "function f(a?: 1, b: 2) { return b }",
                "function f(a    , b   ) { return b }",
            ),
            (
                "class A { [k: boolean]: 1; a = 1 }",
                "class A {                  a = 1 }",
            ),
            (
                "class A<T> { [k: 'a']: 1; a = 1 }",
                "class A    {              a = 1 }",
            ),
            (
                "declare namespace N { f(); } a()",
                "                             a()",
            ),
            ("declare const a: 1 = 1; a()", "                        a()"),
            (
                "declare class A { a = 1 } a()",
                "                          a()",
            ),
            (
                "declare function* f(): any; a()",
                "                            a()",
            ),
            (
                "function* f(): any; function* f() {}",
                "                    function* f() {}",
            ),
            (
                "class A { set a(v?: 1) { b } }",
                "class A { set a(v    ) { b } }",
            ),
            (
                "class A { set a(v: 1 = 1) { b } }",
                "class A { set a(v    = 1) { b } }",
            ),
            ("a = { set a(v = 1) { b } }", "a = { set a(v = 1) { b } }"),
            (
                "class A { set a(v: 1): void { b } }",
                "class A { set a(v   )       { b } }",
            ),
            ("function f<>() { return 1 }", "function f  () { return 1 }"),
            ("a<>(b)", "a  (b)"),
            (
                "abstract class A { private abstract a: 1 }",
                "         class A {                       }",
            ),
            (
                "abstract class A { static abstract a: 1; b = 1 }",
                "         class A {                       b = 1 }",
            ),
            ("type A = [a?: 1, b: 2]; a()", "                        a()"),
            ("type A = readonly 1; a()", "                     a()"),
            ("type A = [...a?: 1[]]; a()", "                       a()"),
            ("type A = [a: 1?]; a()", "                  a()"),
            ("type A = [a: ...1[]]; a()", "                      a()"),
            ("let a!: number = 1", "let a          = 1"),
            ("let a!", "let a "),
            ("import type A = B.C; a()", "                     a()"),
            ("a<1>.b", "a   .b"),
            ("type A<string> = 1; a()", "                    a()"),
            ("type string = 1; a()", "                 a()"),
            ("a<b,>()", "a    ()"),
            ("let a: B<c,> = new B<c,>", "let a        = new B    "),
            ("class A extends B<c,> {}", "class A extends B     {}"),
            (
                "interface A extends B, {} a()",
                "                          a()",
            ),
            (
                "class A implements this { a = 1 }",
                "class A                 { a = 1 }",
            ),
            (
                "class A implements B, null, B<c,> {}",
                "class A                           {}",
            ),
            ("a as b = 1", "a      = 1"),
            (
                "let c = a.b satisfies d += 1",
                "let c = a.b             += 1",
            ),
            (
                "(a) as b ??= c as d = <e>f = 1",
                "(a)      ??= c      =    f = 1",
            ),
            (
                "[a as b = 1, { c: d as e = 1 }] = f",
                "[a      = 1, { c: d      = 1 }] = f",
            ),
        ],
    );
    // The name of a member that is a number in a string: node runs it.
    for source in [
        "enum A { '1', b }",
        "enum A { ['1'] = 1, [`-1`] = 2 }",
        "declare enum A { '1' }",
    ] {
        check_typescript(source, Goal::Script).expect(source);
    }
    // What the parser cannot read stays an error.
    for source in [
        "type A = ;",
        "let a: 1 2",
        "class A { private abstract }}",
        "f(a?: 1, b: 2)",
        // As in node 24.
        "enum A { 1 }",
        "enum A { [1] = 1 }",
        "a() as b = 1",
        "a + b as c = 1",
        "[a] as b = 1",
        "({ a } as b) = 1",
        "a?.b as c = 1",
        "function f(a = 1): void; function f(a) {}",
        "interface A { a(b = 1): void }",
        "type A = (b = 1) => void",
        "class A { declare #a: 1 }",
        "interface A<out in T> {}",
    ] {
        assert!(
            check_typescript(source, Goal::Script).is_err(),
            "{source:?}"
        );
    }
}

/// `await` in a module and `yield` in a generator are names where a text has no meaning at run time.
#[test]
fn a_reserved_word_is_a_name_in_a_declaration() {
    for source in [
        "export declare const await: 1; a()",
        "export declare function await(): void; a()",
        "export declare class await {} a()",
        "export declare namespace await {} a()",
        "function* g() { interface A { m(yield: 1): void; new (yield: 1): A } } a()",
    ] {
        check_typescript(source, Goal::Module).expect(source);
    }
    for source in [
        "export const await = 1",
        "function* g() { function f(a = yield) {} }",
        "function* g() { interface A { m(a = yield): void } }",
    ] {
        assert!(
            check_typescript(source, Goal::Module).is_err(),
            "{source:?}"
        );
    }
    // So it is no operator there, with `export` (since oxc 0.165) as without it.
    for (source, column) in [
        ("declare const a = await b;", 19),
        ("declare let a: 1 = await 1;", 20),
        ("declare class A { [await a]: 1 }", 20),
        ("declare class A extends (await b) {}", 26),
        ("declare namespace A { const a = await 1 }", 33),
    ] {
        let text = "SyntaxError: await is only valid in async functions and the top level bodies of modules";
        assert_eq!(
            error(source, Goal::Module),
            format!("1:{column}: {text}"),
            "{source:?}"
        );
        let source = format!("export {source}");
        let column = column + "export ".len();
        assert_eq!(
            error(&source, Goal::Module),
            format!("1:{column}: {text}"),
            "{source:?}"
        );
    }
}

/// The parser sees the wrapper function of a CommonJS module, so it takes every import and export for
/// one that is not at the top level. What has no value goes away, and the messages for the rest are
/// those of JavaScript.
#[test]
fn a_commonjs_module_has_imports_of_types() {
    let compile = |text: &str| {
        let source = format!("(function (exports, require, module) {{ {text}\n}})");
        super::compile_typescript_wrapper(&source, TsFlags::DEFAULT).map(|_| ())
    };
    for text in [
        "import type a from 'm'; let b: a = 1;",
        "import type { a } from 'm'; module.exports = 1;",
        "import type * as a from 'm';",
        "export type a = 1; export interface b {} export type { a as c };",
        "export declare const a: 1;",
        "import a = require('m'); export = a;",
        "import a = b.c; export import d = require('m');",
    ] {
        compile(text).expect(text);
    }
    for (text, message) in [
        (
            "import a from 'm';",
            "Cannot use import statement outside a module",
        ),
        (
            "import 'm';",
            "Cannot use import statement outside a module",
        ),
        ("export const a = 1;", "Unexpected token 'export'"),
        ("export default 1;", "Unexpected token 'export'"),
        ("export {};", "Unexpected token 'export'"),
        // An error that stops the parser comes first.
        ("import a from 'm'; let b = ;", "Unexpected token ';'"),
    ] {
        let error = compile(text).expect_err(text).to_string();
        assert!(error.contains(message), "{text}: {error}");
    }
}

/// The body of an `if`, a loop or a label is no place for an import, an export or a declaration.
#[test]
fn a_declaration_is_no_body() {
    for statement in [
        "import 'm'",
        "import a from 'm'",
        "import a = b",
        "export default 1",
        "export let a = 1",
        "export * from 'm'",
        "export {}",
        "export = 1",
        "function f(): 1;",
        "declare let a: 1",
        "enum E {}",
        "namespace N { f() }",
    ] {
        for start in [
            "if (a) ",
            "if (a) ; else ",
            "while (a) ",
            "for (const b of a) ",
            "a: ",
        ] {
            let source = format!("{start}{statement}");
            for goal in [Goal::Script, Goal::Module] {
                let error = error(&source, goal);
                assert!(error.contains("SyntaxError"), "{source:?}: {error}");
            }
        }
        let source = format!("do {statement}; while (a)");
        assert!(error(&source, Goal::Module).contains("SyntaxError"));
    }
    check_typescript("if (a) function f(): 1 { return 1 }", Goal::Script).expect("sloppy");
}

/// The parser does not look for two exports of one name in a TypeScript text.
#[test]
fn two_exports_of_one_name_are_an_error() {
    let error = |source: &str, ts: bool| {
        let checked = if ts {
            check_typescript(source, Goal::Module).map(|_| ())
        } else {
            check_early_errors(source, SourceOpts::module())
        };
        checked.err().map(|error| error.to_string())
    };
    for source in [
        "let a; export { a as default }; export { a as default }",
        "let a; export { a as default }; export default 1",
        "export default 1; let a; export { a as default }; export { a as default }",
        "export * as default from 'm'; export default function f() {}",
        "export * as a from 'm'; export const a = 1",
        "export { a } from 'm'; export { 'a' } from 'm'",
        "export const { a, b: [c], ...d } = 1; export { c, d }",
        "export function f() {} export class g {} export { f, g }",
        "export let a; export { a }; export default 1; export default 2",
        "export default 1; export default 2; export let a; export { a }",
        "export /* a */ default 1; export default class {}",
        "let a, b; export { a as 'x y' }; export { b as 'x y' }",
        "import { a } from 'm'; export { a }; export { a }",
    ] {
        let js = error(source, false);
        assert!(js.is_some(), "{source:?}");
        assert_eq!(error(source, true), js, "{source:?}");
    }
    for (source, ok) in [
        (
            "export type a = 1; export const a = 1; export type { a as b }; export { a as b }",
            true,
        ),
        (
            "export default interface A {} export default class {}",
            true,
        ),
        (
            "export default function f(): 1; export default function f(a: 1): 1; export default function f() {}",
            true,
        ),
        ("export enum E { A } export enum E { B = 1 }", true),
        (
            "export namespace N { let a } export namespace N { let b }",
            true,
        ),
        ("export function f() {} export namespace f { let a }", true),
        (
            "export declare const a: 1; const b = 1; export { b as a }",
            true,
        ),
        ("export enum E { A } const F = 1; export { F as E }", false),
        (
            "export namespace N { let a } const F = 1; export { F as N }",
            false,
        ),
        ("export const a: 1 = 1; export { a }", false),
    ] {
        assert_eq!(error(source, true).is_none(), ok, "{source:?}");
    }
}

/// `export declare` in a namespace makes the name an export, as in node and TypeScript.
#[test]
fn a_declared_export_of_a_namespace_is_read_from_it() {
    for (declare, same, uses) in [
        (
            "export declare var a: 1, b: 2;",
            "export var a, b;",
            "f(a, b)",
        ),
        (
            "export declare let [a, { b }]: any;",
            "export var a, b;",
            "f(a, b)",
        ),
        ("export declare enum a { A = 1 }", "export var a;", "f(a.A)"),
        (
            "export declare namespace a { let b }",
            "export var a;",
            "f(a.b)",
        ),
        ("export declare function a(): 1;", "", "f(a)"),
        ("export declare class a {}", "", "f(a)"),
        ("declare let a: 1;", "", "f(a)"),
        ("export type a = 1;", "", "f(a)"),
    ] {
        let code = |text: &str| {
            let source = format!("namespace N {{ {text:40}{uses} }}");
            let unit = compile_typescript(
                &source,
                Goal::Script,
                TsFlags::DEFAULT,
                CompileOptions::default(),
            );
            let unit = unit.unwrap_or_else(|error| panic!("{source:?}: {error}"));
            let text = disassemble(unit.unit());
            let lines = text.lines().filter(|line| !line.starts_with("source_hash"));
            lines.collect::<Vec<_>>().join("\n")
        };
        assert_eq!(code(declare), code(same), "{declare:?}");
        let is_member = code(declare) != code("");
        assert_eq!(is_member, !same.is_empty(), "{declare:?}");
    }
}

/// The body of a namespace and the initializers of an enum are those of a function: what cannot
/// leave a function is an error there, as in the program that node makes.
#[test]
fn a_namespace_and_an_enum_are_functions() {
    let mut wrong = Vec::new();
    for body in [
        "async function f() { namespace N { await 1 } }",
        "async function f() { namespace N { for await (const a of b); } }",
        "async function f() { namespace N { await using a = b; } }",
        "function* f() { namespace N { yield 1 } }",
        "async function f() { enum E { A = await 1 } }",
        "async function f() { enum E { A = [await 1].length } }",
        "function* f() { enum E { A = yield 1 } }",
        "for (;;) { namespace N { break } }",
        "for (;;) { namespace N { continue } }",
        "a: { namespace N { break a } }",
        "a: for (;;) { namespace N { { continue a } } }",
        "class A extends B { m() { namespace N { super.x } } }",
        "class A extends B { constructor() { namespace N { super() } } }",
        "class A extends B { m() { enum E { A = super.x } } }",
        "class A extends B { constructor() { enum E { A = super() } } }",
    ] {
        for goal in [Goal::Script, Goal::Module] {
            if check_typescript(body, goal).is_ok() {
                wrong.push((body, goal));
            }
        }
    }
    for body in [
        "namespace N { await 1 }",
        "namespace N { for await (const a of b); }",
        "namespace N { await using a = b; }",
        "enum E { A = await 1 }",
    ] {
        if check_typescript(body, Goal::Module).is_ok() {
            wrong.push((body, Goal::Module));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for body in [
        "async function f() { namespace N { (async () => await 1)() } }",
        "function f() { namespace N { export const a = arguments, b = new.target } }",
        "class A { m() { namespace N { ({ m() { super.x } }) } } }",
        "function f() { namespace N { return } }",
        "namespace N { a: for (;;) { break a } }",
    ] {
        check_typescript(body, Goal::Module).unwrap_or_else(|error| panic!("{body:?}: {error}"));
    }
}

/// `return` in the body of a namespace needs a function of the file around it, as in node. The text
/// of a CommonJS module has a wrapper function.
#[test]
fn a_namespace_at_the_top_level_has_no_return() {
    for (body, ok) in [
        ("namespace N { return 1 }", false),
        ("namespace N { if (a) { return } }", false),
        (
            "function f() {} namespace N { namespace M { return } }",
            false,
        ),
        ("namespace N { (() => { return 1 })() }", true),
        ("namespace N { export function f() { return 1 } }", true),
        ("function f() { namespace N { return } }", true),
        ("const f = () => { namespace N { return } }", true),
        ("return; namespace N { a() }", true),
    ] {
        let source = format!("(function (exports, require) {{ {body} }})");
        let unit = compile_typescript_wrapper(&source, TsFlags::DEFAULT);
        assert_eq!(unit.is_ok(), ok, "{body:?}: {:?}", unit.err());
    }
}

/// The constants are bounded: the unit of a short text is short, and no string of an enum can take
/// all the memory. The program makes the long strings.
#[test]
fn long_strings_of_an_enum_are_no_constants() {
    for step in ["A + A", "`${A}${A}`"] {
        let mut source = String::from("enum E { A0 = 'aaaaaaaaaaaaaaaa'");
        for i in 1..=40 {
            let last = format!("A{}", i - 1);
            source.push_str(&format!(", A{i} = {}", step.replace('A', &last)));
        }
        source.push_str(" } f(E.A40, E.A3)");
        let options = CompileOptions::default();
        let unit = compile_typescript(&source, Goal::Script, TsFlags::DEFAULT, options)
            .unwrap_or_else(|error| panic!("{source}: {error}"));
        let longest = unit.unit().strings.iter().map(|s| s.len()).max();
        assert!(longest <= Some(1024), "{step}: {longest:?}");
    }
}

/// The names of `.init` and `.N` are in no text.
#[test]
fn a_javascript_unit_has_no_flag() {
    let options = CompileOptions::default();
    for opts in [SourceOpts::script(Strictness::Strict), SourceOpts::module()] {
        let unit = compile(
            "class A { a = 1; constructor(b) { this.b = b } }",
            opts,
            options,
        );
        assert_eq!(unit.expect("compiles").unit().header.typescript, None);
    }
    for source in ["let a: number", "enum E {}", "a as any", "namespace N {}"] {
        let js = SourceOpts::script(Strictness::Sloppy);
        assert!(compile(source, js, options).is_err(), "{source:?}");
    }
}

/// Every nesting form of JavaScript has the same end as a TypeScript text: it compiles, or it is a
/// RangeError.
#[test]
fn deep_javascript_ends_in_the_same_way() {
    for form in FORMS {
        for n in [10, 400, 30_000] {
            let source = (form.build)(n);
            let (goal, opts) = if form.module {
                (Goal::Module, SourceOpts::module())
            } else {
                (Goal::Script, SourceOpts::script(Strictness::Sloppy))
            };
            let js = check_early_errors(&source, opts);
            let ts = check_typescript(&source, goal);
            match (&js, &ts) {
                (Ok(()), Ok(_)) => {}
                (Err(CompileError::Range(_)), Err(CompileError::Range(_))) => {}
                _ => panic!("{} n={n}: js {js:?}, ts {ts:?}", form.name),
            }
        }
    }
}

/// Deep types and deep forms of TypeScript, up to a million levels: a result or a RangeError, and
/// the process stays alive.
#[test]
fn deep_types_never_abort() {
    let forms: &[(&str, &str, &str, &str)] = &[
        ("let a: ", "(", "1", ")"),
        ("let a: ", "[", "1", "]"),
        ("let a: ", "{ a: ", "1", " }"),
        ("let a: ", "A<", "1", " >"),
        ("let a: 1", "[]", "", ""),
        ("let a: ", "keyof ", "1", ""),
        ("let a: ", "() => ", "1", ""),
        ("let a: ", "new () => ", "1", ""),
        ("let a: ", "(b: ", "1", ") => 1"),
        ("let a: 1", " | 1", "", ""),
        ("let a: ", "1 extends 1 ? 1 : ", "1", ""),
        ("let a: ", "1 extends (", "1", ") ? 1 : 1"),
        ("let a: ", "`${", "1", "}`"),
        ("let a: b", ".c", "", ""),
        ("let a: b", "['c']", "", ""),
        ("let a: ", "{ [K in ", "1", "]: 1 }"),
        ("type A = ", "import('a', { with: {} }).B<", "1", " >"),
        ("let a = b", " as any", "", ""),
        ("let a = b", " satisfies any", "", ""),
        ("let a = b", "!", "", ""),
        ("let a = ", "<any>", "b", ""),
        ("let a = ", "(<any>(", "b", " as any))"),
        ("let a = ", "<T>(b: T) => ", "b", ""),
        ("let a = b", "!.c", "", ""),
        ("", "namespace N { ", "1", " }"),
        ("", "namespace N { export ", "let a = 1", " }"),
        ("", "namespace N { export ", "type A = 1", " }"),
        ("namespace N", ".M", " { export const a = 1 }", ""),
        ("", "enum E { A = (() => { ", "", " })() }"),
        ("enum E { A = 1", " + 1", " }", ""),
        ("enum E { A = ", "-", "1 }", ""),
        ("enum E { A = ", "(", "1", ") }"),
        ("enum E { A = ", "`${", "1", "}` }"),
        ("enum E { A = 1", ", A", " }", ""),
        ("", "class A { constructor(public a = ", "1", ") {} }"),
        (
            "",
            "class A extends B { constructor(public a) { (super()); ",
            "",
            " } }",
        ),
        ("", "function f() { type A = 1; ", "", " }"),
        ("", "declare module 'm' { ", "", " }"),
        ("", "declare global { ", "", " }"),
        ("interface A { a: ", "{ b(): ", "1", " } }"),
        ("", "class A { a = new ", "A", " }"),
        ("", "class A { a = 1; b = class ", "", " }"),
        ("", "class A { a = [() => class ", "", " {}]; #b = 1 }"),
        ("delete ", "(", "a.b as any", ")"),
        ("enum E { A = 1 } ", "(", "E.A", ")()"),
        ("", "(", "'use strict' as any", ")"),
        ("function f(): ", "asserts a is ", "1", " {}"),
    ];
    let levels: &[usize] = if cfg!(debug_assertions) {
        &[1, 60, 1_000, 20_000]
    } else {
        &[1, 60, 1_000, 5_000, 20_000, 1_000_000]
    };
    for (head, open, middle, close) in forms {
        for &n in levels {
            let mut source = String::from(*head);
            source.push_str(&open.repeat(n));
            source.push_str(middle);
            source.push_str(&close.repeat(n));
            for (goal, define) in [(Goal::Script, true), (Goal::Module, false)] {
                let options = CompileOptions::default();
                let flags = TsFlags {
                    use_define_for_class_fields: define,
                    ..TsFlags::DEFAULT
                };
                match compile_typescript(&source, goal, flags, options) {
                    Ok(_) | Err(CodegenError::Compile(CompileError::Range(_))) => {}
                    Err(CodegenError::Compile(CompileError::Syntax(_))) if n > 0 => {}
                    Err(other) => panic!("{head}{open} n={n}: {other}"),
                }
            }
        }
    }
}

/// The marker of an enum read, the statements of a constructor and those of an enum are under
/// nodes that the walk measured: the deepest tree is still in the cap.
#[test]
fn the_deepest_enum_reads_compile_or_are_a_range_error() {
    for step in [0, 1, 2, 3, 5, 8] {
        for (head, open, middle, close) in [
            ("enum E { A = 1 } ", "[", "E.A", "]"),
            ("enum E { A = 1 } ", "(() => ", "E.A", ")"),
            ("namespace N { export let v = 1; ", "[", "v", "]"),
            (
                "",
                "[class A extends B { constructor(public a) { [super()] } }, ",
                "1",
                "]",
            ),
        ] {
            let end = if head.starts_with("namespace") {
                "}"
            } else {
                ""
            };
            let deepest = |n: usize| {
                let source = format!("{head}{}{middle}{}{end}", open.repeat(n), close.repeat(n));
                compile_typescript(
                    &source,
                    Goal::Script,
                    TsFlags::DEFAULT,
                    CompileOptions::default(),
                )
            };
            // Bisect the last `n` that compiles, then look around it. A debug build looks near it.
            let near = if cfg!(debug_assertions) { 64 } else { 1 };
            let (mut good, mut bad) = (1, 20_000);
            assert!(deepest(good).is_ok(), "{open}");
            assert!(deepest(bad).is_err(), "{open}");
            while bad - good > near {
                let middle = usize::midpoint(good, bad);
                if deepest(middle).is_ok() {
                    good = middle
                } else {
                    bad = middle
                }
            }
            match deepest(bad + step) {
                Err(CodegenError::Compile(CompileError::Range(_))) => {}
                other => panic!("{open} n={}: {:?}", bad + step, other.err()),
            }
            if step == 0 {
                assert!(good > 100, "{open}: only {good} levels");
            }
        }
        if cfg!(debug_assertions) {
            break;
        }
    }
}

/// Lists of many enums and namespaces, each with a name of its own or all with one: four times the
/// text takes about four times as long, not 16 times.
#[test]
fn many_names_are_linear() {
    let n = if cfg!(debug_assertions) {
        8_000
    } else {
        100_000
    };
    let time = |part: &str, n: usize| {
        let source: String = (0..n).map(|i| part.replace('$', &i.to_string())).collect();
        let start = std::time::Instant::now();
        let options = CompileOptions::default();
        compile_typescript(&source, Goal::Module, TsFlags::DEFAULT, options)
            .unwrap_or_else(|error| panic!("{part}: {error}"));
        start.elapsed().as_secs_f64()
    };
    for part in [
        "enum E$ { A } namespace N$ { f(E$.A) }\n",
        "namespace N$ { export const a = 1 } enum E$ { A = f() }\n",
        "enum E$ { A } namespace E$ { export let b = 1; f(b) }\n",
        "enum E { A$ } namespace E { export let b$ = 1; f(b$) }\n",
        "namespace N { export enum E { A$ = f(() => A$) } let v$ = E }\n",
        "export namespace N { export namespace M { export let v$ = 1; v$++ } }\n",
        "namespace N { const N = 1; f(N) }\n",
        "class E$ { a = 1 } namespace E$ { export const b = E$ }\n",
    ] {
        // The clock is that of a busy machine: one good round of three is enough.
        let good = (0..3).any(|_| {
            let (quarter, all) = (time(part, n / 4), time(part, n));
            println!("{part:?} {n}: {quarter:.3} s, {all:.3} s");
            all < quarter * 9.0 + 0.2
        });
        assert!(good, "{part}");
    }
}

/// Long flat texts take a time that grows with the length, not with its square.
#[test]
fn long_texts_are_linear() {
    let n = if cfg!(debug_assertions) {
        3_000
    } else {
        60_000
    };
    for part in [
        "type A = 1\n",
        "interface I { a: 1 }\n",
        "'a';\n",
        "'a'; type A = 1\n",
        "var _ = <any>b;\n",
        "enum E { A, B }\n",
        "namespace N { export let v = 1; v++; }\n",
        "namespace N { type A = 1 }\n",
        "(class A { constructor(public a) {} });\n",
        "function f(a: 1): 1;\n",
        "import('a' as any);\n",
    ] {
        let mut source = String::from("type A = 1; ");
        source.push_str(&part.repeat(n));
        source.push_str("function f() {}");
        let start = std::time::Instant::now();
        let options = CompileOptions::default();
        compile_typescript(&source, Goal::Script, TsFlags::DEFAULT, options)
            .unwrap_or_else(|error| panic!("{part}: {error}"));
        let time = start.elapsed();
        assert!(time.as_secs() < 60, "{part}: {time:?}");
    }
    // Every node of the sum starts at the first `<`.
    let source = format!("{}x{}", "<any>".repeat(n / 4), "+1".repeat(n / 4));
    let start = std::time::Instant::now();
    let checked = check_typescript(&source, Goal::Script);
    let time = start.elapsed();
    assert!(time.as_secs() < 60, "{time:?}");
    assert!(!matches!(checked, Err(CompileError::Syntax(_))));
}

#[rustfmt::skip]
const NODE_SCRIPTS: &[(&str, &str)] = &[
    ("let a: number = 1, b!: string;",
     "let a         = 1, b         ;"),
    ("const f = (x?: number, ...r: string[]): void => {};",
     "const f = (x         , ...r          )       => {};"),
    ("const f = <T,>(x: T) => x;",
     "const f =     (x   ) => x;"),
    ("const f = async <T>(x: T): Promise<T> => x;",
     "const f = async    (x   )             => x;"),
    ("const f = async <T>\n(x: T) => x;",
     "const f = async (  \n x   ) => x;"),
    ("const f = (x: number):\n  number => x;",
     "const f = (x          \n       ) => x;"),
    ("const f = async (x)\n: any => x;",
     "const f = async (x \n    ) => x;"),
    ("function f<T>(this: Window, x?: T): x is T { return true }",
     "function f   (              x    )         { return true }"),
    ("function f(this: void) {}",
     "function f(          ) {}"),
    ("function f(a: 1): void;\nfunction f(a) {}",
     "                       \nfunction f(a) {}"),
    ("a as any as T; b satisfies T; c!; d!.e![0]!();",
     "a            ; b            ; c ; d .e [0] ();"),
    ("x = a as any\n(b)",
     "x = a ;     \n(b)"),
    ("x = a!\n(b)",
     "x = a \n(b)"),
    ("x = a satisfies T\n`t`",
     "x = a ;          \n`t`"),
    ("type A = 1\n(b)",
     "          \n(b)"),
    ("f()\ntype A = 1\n(b)",
     "f()\n;         \n(b)"),
    ("f()\ntype A = 1\n<any>(b)",
     "f()\n;         \n     (b)"),
    ("if (a) { b }\ninterface I {}\n[c]",
     "if (a) { b }\n;             \n[c]"),
    ("type A = { a: 1;\n b: \"é日😀\" }",
     "                \n     \u{A0}\u{2002} ﻿   "),
    ("interface A<T> extends B<T> { (x: 1): 2 }",
     "                                         "),
    ("declare const x: 1, y: 2;",
     "                         "),
    ("declare function f(): void;",
     "                           "),
    ("declare module \"m\" { const a: 1 }",
     "                                 "),
    ("declare global { interface W {} }",
     "                                 "),
    ("namespace N { type A = 1; export namespace M {} }",
     "                                                 "),
    ("abstract class A<T> extends B<T> implements C, D<T> { abstract a: 1; abstract m(): void; private b?: 2 = 2; readonly c!: 3; static readonly d: 4; declare e: 5; [k: string]: any; public m2(): void {} m3(): void; m3() {} constructor(); constructor(a?: 1) { super() } private static async *g<T>(): any {} }",
     "         class A    extends B                       {                                            b     = 2;          c    ; static          d   ;                                        m2()       {}             m3() {}                constructor(a    ) { super() }         static async *g   ()      {} }"),
    ("class A { get\n: 1\n x() {} }",
     "class A { get\n;  \n x() {} }"),
    ("class A { a = 1\n declare b\n [c] = 2 }",
     "class A { a = 1\n ;        \n [c] = 2 }"),
    ("class A { a = 1\n private *g() {} }",
     "class A { a = 1\n ;       *g() {} }"),
    ("class A { \"a\"?: 1; 2!: 3; [\"x\"]?: 4; #p?: 5 }",
     "class A { \"a\"    ; 2    ; [\"x\"]    ; #p     }"),
    ("new A<B>; f<T>(x); a?.<T>(x); a?.b<T>(x); t<T>`x`; const g = f<T>;",
     "new A   ; f   (x); a?.   (x); a?.b   (x); t   `x`; const g = f   ;"),
    ("try {} catch (e: unknown) {}",
     "try {} catch (e         ) {}"),
    ("for (const x of y as any) {}",
     "for (const x of y       ) {}"),
    ("for (const k in o as {}) {}",
     "for (const k in o      ) {}"),
    ("enumx = 1; typex = 2",
     "enumx = 1; typex = 2"),
    ("({ a: 1 as 1, m<T>(x: T): T { return x }, get b(): 1 { return 1 }, async *g<T>() {} });",
     "({ a: 1     , m   (x   )    { return x }, get b()    { return 1 }, async *g   () {} });"),
    ("let x: typeof import(\"a\"), y: `a${string}b`, z: /* c */ 1 /* d */;",
     "let x                    , y               , z            /* d */;"),
    ("let { a, b: [c] }: any = {}",
     "let { a, b: [c] }      = {}"),
    ("var v: { new (): any; readonly [K in T]?: U };",
     "var v                                        ;"),
    ("(a as any) = 1; (b!).c = 2; [(d as any)] = e; ({ f: (g as any) } = h);",
     "(a       ) = 1; (b ).c = 2; [(d       )] = e; ({ f: (g       ) } = h);"),
    ("return1: for (;;) { break return1 }",
     "return1: for (;;) { break return1 }"),
];

#[rustfmt::skip]
const NODE_MODULES: &[(&str, &str)] = &[
    ("import type A from \"a\"; import type { B } from \"b\"; import type * as C from \"c\";",
     "                                                                                "),
    ("import { type A, b, type C as D } from \"x\"; import E, { type F } from \"y\";",
     "import {         b,             } from \"x\"; import E, {        } from \"y\";"),
    ("import { type A } from \"x\";",
     "import {        } from \"x\";"),
    ("export type { A } from \"x\"; export type * from \"y\"; export type * as Z from \"z\";",
     "                                                                                "),
    ("export { type A, b, type C as D } from \"x\";",
     "export {         b,             } from \"x\";"),
    ("export type T = 1; export interface I {} export declare const x: 1; export declare class C {}",
     "                                                                                             "),
    ("export default interface I {}",
     "                             "),
    ("export function f(): void; export function f() {}",
     "                           export function f() {}"),
    ("export default function (a: 1): 1; export default function (a) {}",
     "                                   export default function (a) {}"),
    ("export abstract class A {} export default abstract class B {}",
     "export          class A {} export default          class B {}"),
    ("type A = 1; export type { A };",
     "                              "),
    ("import a, { type b as c, type as d } from \"x\"; import type from \"y\";",
     "import a, {              type as d } from \"x\"; import type from \"y\";"),
    ("let a; export { a, type B };",
     "let a; export { a,        };"),
];

#[test]
fn script_with_completion_matches_blanked_js_and_enforces_strictness() {
    for strictness in [Strictness::Sloppy, Strictness::Strict] {
        let source = "(function (s: string): Promise<object> { return import(s); })\n";
        let blanked = "(function (s        )                  { return import(s); })\n";
        let mut typed =
            compile_typescript_script_with_completion(source, strictness, TsFlags::DEFAULT)
                .expect("compiles")
                .into_inner();
        assert_eq!(typed.header.typescript.take(), Some(TsFlags::DEFAULT));
        assert_eq!(typed.header.strict, strictness == Strictness::Strict);
        let plain = compile_script_with_completion(blanked, strictness)
            .expect("plain compiles")
            .into_inner();
        assert_eq!(typed, plain);
    }
    // Strict-mode early errors are enforced when Strictness::Strict is requested.
    let bad_strict = "(function (a: number, a: number): number { return a; })";
    assert!(
        compile_typescript_script_with_completion(bad_strict, Strictness::Strict, TsFlags::DEFAULT)
            .is_err()
    );
    assert!(
        compile_typescript_script_with_completion(bad_strict, Strictness::Sloppy, TsFlags::DEFAULT)
            .is_ok()
    );
}
