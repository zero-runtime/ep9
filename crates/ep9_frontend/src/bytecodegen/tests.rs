//! Golden disassembly tests and unit tests.
//!
//! Each golden case compiles a small program and compares the full disassembly with
//! `golden/<name>.txt`. Re-bless after a reviewed change:
//!
//! ```text
//! EP9_BLESS=1 cargo test -p ep9_frontend --lib bytecodegen::tests
//! ```

use std::fmt::Write as _;
use std::path::PathBuf;

use ep9_bytecode::{Opcode, OpcodeFlags, VerifiedUnit};

use super::{CodegenError, CompileOptions, Determinism, check_determinism};
use crate::{SourceOpts, Strictness, compile, compile_module, compile_script};

#[derive(Clone, Copy)]
enum Mode {
    Sloppy,
    Strict,
    Module,
}

impl Mode {
    fn opts(self) -> SourceOpts {
        match self {
            Mode::Sloppy => SourceOpts::script(Strictness::Sloppy),
            Mode::Strict => SourceOpts::script(Strictness::Strict),
            Mode::Module => SourceOpts::module(),
        }
    }
}

use Mode::{Module, Sloppy, Strict};

/// (name, mode, source). The name is the golden file name.
const CASES: &[(&str, Mode, &str)] = &[
    // ---- literals ----
    (
        "lit-numbers",
        Sloppy,
        "0; 1; -1; 2147483647; 2147483648; 1.5; -0; 1e300; 0.1 + 0.2;",
    ),
    (
        "lit-strings",
        Sloppy,
        r#"0; "a"; "\u00e9"; "\u4e2d"; "\uD800"; "\uD83D\uDE00"; ""; 'x' + "y"; "\0\n";"#,
    ),
    ("lit-bigint", Sloppy, "0n; 42n; 18446744073709551616n; -5n;"),
    ("lit-regexp", Sloppy, "/a+b/; /x/dgimsuy; /[a]/v;"),
    (
        "lit-template",
        Sloppy,
        "var a, b; `x`; `${a}`; `a${a}b${b}c`; `${a}${b}`;",
    ),
    (
        "lit-tagged-template",
        Sloppy,
        "var t, o; t`a${1}b`; o.m`\\u{`; t``;",
    ),
    ("lit-oddballs", Sloppy, "null; true; false; void 0; this;"),
    (
        "lit-array",
        Sloppy,
        "var x, y; []; [1, 2, 3]; [x, 1, y]; [1, , 2]; [[1], [2, 3]]; [...x]; [1, ...x, y, , ];",
    ),
    (
        "lit-object",
        Sloppy,
        "var x, k; ({}); ({a: 1, b: 'c'}); ({a: x, b: 2}); ({a: 1, a: 2}); ({[k]: 1, b: x}); ({x}); ({...x}); ({a: 1, ...x, b: 2}); ({__proto__: null, a: 1}); ({'__proto__': x}); ({__proto__}) ; ({1: 2, 1.5: 3});",
    ),
    (
        "lit-object-methods",
        Sloppy,
        "var k; ({m() { return 1; }, get g() { return 2; }, set g(v) {}, [k]() {}, get [k]() {}, f: function() {}, a: () => 1, [k]: function() {}});",
    ),
    (
        "lit-object-super",
        Sloppy,
        "({m() { return super.x; }, n() { super.y = 1; return super[1]; }});",
    ),
    // ---- operators ----
    (
        "op-arith",
        Sloppy,
        "function f(a, b) { return [a + b, a - 1, a * b, a / 2, a % b, a ** 2, a | b, a & 1, a ^ b, a << 2, a >> b, a >>> 1]; }",
    ),
    (
        "op-compare",
        Sloppy,
        "function f(a, b) { return [a == b, a != b, a === b, a !== b, a < b, a <= b, a > b, a >= b, a in b, a instanceof b]; }",
    ),
    (
        "op-unary",
        Sloppy,
        "function f(a) { return [-a, +a, ~a, !a, typeof a, void a, -1, -0]; }",
    ),
    (
        "op-not",
        Sloppy,
        "function f(a, b) { !0; if (!a) return [!0, !1, !'', !null, !!2, !!!a, !!a, !!(a < b), !(a in b), !!(a != b), !(a !== b), !!delete a.b]; while (!0) if (!1) a = {x: !0, y: !1}; else if (a === !0 || !1 === b.c) return !!(a & 1); return a ? {x: !0, y: a} : !!!!0; }",
    ),
    (
        "op-typeof",
        Sloppy,
        "typeof undeclared; typeof undeclared === 'undefined'; let t; typeof t == 'number'; typeof t !== 'object';",
    ),
    (
        "op-delete",
        Sloppy,
        "var o, k; delete o.a; delete o[k]; delete x; delete o; delete 1; delete o?.a;",
    ),
    (
        "op-delete-strict",
        Strict,
        "var o, k; delete o.a; delete o[k];",
    ),
    (
        "op-logical",
        Sloppy,
        "function f(a, b, c) { return [a && b, a || b, a ?? b, a && b || c, a ? b : c]; }",
    ),
    ("op-comma", Sloppy, "var a, b; a = (1, 2, b);"),
    (
        "op-eval-order",
        Sloppy,
        "function f(a) { return a + (a = 1); }",
    ),
    (
        "op-null-compare",
        Sloppy,
        "function f(a) { return [a === null, a !== null, a == null, a === undefined, a !== void 0, void 0 !== a.b]; }",
    ),
    (
        "op-literal-left",
        Sloppy,
        "function f(a, o) { return [0 < a, 1 >= a, null === a, 'x' == a, 'object' == typeof a, 2 * a, 1 + a, 3 & o.x]; } if (null == g) g(); if (1 < f.x) g();",
    ),
    (
        "op-number-operands",
        Sloppy,
        "function f(a) { return [a & 0xffffffff, a | 0x80000000, a ^ -1, a * -2, a % -3, a << -1, a | 0.5, a & 1e300, a ** -1, a / -0]; }",
    ),
    (
        "op-undefined",
        Sloppy,
        "function f(a) { return [undefined, typeof undefined, a === undefined, void 0 === a, void a]; } function g(undefined) { return undefined; } with (f) undefined;",
    ),
    (
        "op-effect",
        Sloppy,
        "function f(a, b) { a && b(); a || b(); a ?? b(); a ? b() : b(1); a && (b = 1); (a == 1 || b) && b(); a, b(); }",
    ),
    (
        "op-logical-boolean",
        Sloppy,
        "function f(a, b, c) { return [a !== b && c, a < b || c, null !== a && 'object' == typeof a, !a && b, !(a && b) || c, a in b && c, a instanceof b || c, (a == b && b == c) || c, (a == b && c) || b, (a == b ?? c) && b, delete a.b ? b : c]; }",
    ),
    // ---- assignment and update ----
    (
        "assign-simple",
        Sloppy,
        "var g; let l; function f(p) { var r; r = 1; p = 2; g = 3; l = 4; return r; }",
    ),
    (
        "assign-compound",
        Sloppy,
        "var g; function f(o, k, a) { a += 1; a -= o; g *= 2; o.x |= 1; o[k] **= a; }",
    ),
    (
        "assign-logical",
        Sloppy,
        "function f(o, a) { a ||= 1; a &&= 2; a ??= 3; o.x ??= 4; o[a] ||= 5; }",
    ),
    (
        "assign-update",
        Sloppy,
        "var g; function f(o, k, a) { a++; ++a; var x = a--; g++; o.x++; --o[k]; return x; }",
    ),
    (
        "assign-const",
        Sloppy,
        "const c = 1; function f() { c = 2; c += 3; }",
    ),
    (
        "assign-named-fn",
        Sloppy,
        "(function g() { g = 1; return g; }); (function h() { 'use strict'; h = 1; });",
    ),
    // ---- variables, scopes, closures ----
    (
        "var-tdz",
        Sloppy,
        "function f() { x; let x = 1; return () => x; }",
    ),
    (
        "var-tdz-closure",
        Sloppy,
        "function f() { const a = 1; const g = () => a; function h() { return a; } { function k() { return a; } } class C { m() { return C; } } return [g, h, C]; }",
    ),
    (
        "var-tdz-known",
        Sloppy,
        "function f() { function g(c) { x; x; if (c) { y; x; y; } else y; y; while (y) y; try { z; } catch { z; } return () => x; } let x = 1, y = 2, z = 3; return g; }",
    ),
    (
        "var-tdz-loop",
        Sloppy,
        "function f() { for (let i = 0; i < 2; i++) { setTimeout(() => i); } }",
    ),
    (
        "var-closure",
        Sloppy,
        "function f(a) { var b = 1; let c = 2; return function g() { return a + b + c; }; }",
    ),
    (
        "var-global-lexical",
        Sloppy,
        "let a = 1; const b = 2; class C {} a = b; function g() { return a + b; }",
    ),
    (
        "var-annex-b",
        Sloppy,
        "function f() { { function g() {} } return g; } if (true) function h() {}",
    ),
    (
        "var-arguments",
        Sloppy,
        "function f(a) { a = 1; return arguments; } function g(a) { 'use strict'; return arguments[0]; }",
    ),
    (
        "var-catch-capture",
        Sloppy,
        "try {} catch (e) { (() => e)(); }",
    ),
    (
        "var-shadow-block",
        Sloppy,
        "function f() { let a = 1; { let a = 2; (() => a)(); } return a; }",
    ),
    ("var-script-this", Sloppy, "var f = () => this; this.x = 1;"),
    (
        "var-direct-eval",
        Sloppy,
        "function f(a) { var b; eval('a + b'); return b; }",
    ),
    ("var-with", Sloppy, "var o = {}; with (o) { x = 1; x; }"),
    (
        "var-with-call",
        Sloppy,
        "var o = {f() {}}; with (o) { f(1); (f)(); }",
    ),
    // ---- functions ----
    (
        "fn-params",
        Sloppy,
        "function f(a, b = a, ...c) { return [a, b, c]; }",
    ),
    (
        "fn-params-pattern",
        Sloppy,
        "function f({a, b: [c] = []}, d) { return a + c + d; }",
    ),
    (
        "fn-params-split",
        Sloppy,
        "function f(a = () => b, b) { var b; var a; return a; }",
    ),
    (
        "fn-arrow",
        Sloppy,
        "var f = (a, b) => a + b; var g = () => { return this; }; var h = x => ({x});",
    ),
    (
        "fn-named-expr",
        Sloppy,
        "var f = function g() { return g; }; var h = function() {}; var i = () => {};",
    ),
    (
        "fn-new-target",
        Sloppy,
        "function F() { return new.target; } function G() { return () => new.target; }",
    ),
    // ---- control flow ----
    (
        "ctl-if",
        Sloppy,
        "function f(a, b) { if (a) return 1; else if (b && a) return 2; else { return 3; } }",
    ),
    (
        "ctl-if-compare",
        Sloppy,
        "function f(a, b) { if (a != b) b(); if (a !== b) b(); if (!(a == b)) b(); if (a < b) b(); if (!(a < b)) b(); if (a, b) b(); if ('string' != typeof a) b(); return !(a !== b); }",
    ),
    (
        "ctl-if-nullish",
        Sloppy,
        "function f(a, b) { if (a == null) b(); if (a != null) b(); if (null == a) b(); if (a === null) b(); if (a !== null) b(); if (a === undefined) b(); if (a !== void 0) b(); if (typeof a == 'undefined') b(); while (a != undefined) a = a.b; }",
    ),
    (
        "ctl-return-conditional",
        Sloppy,
        "function f(a, b) { return a ? b : (b ? 1 : a); } var g = a => a ? 1 : 2; function h(a) { try { return a ? 1 : 2; } finally { a(); } } class C extends f { constructor(a) { return a ? super() : a; } }",
    ),
    (
        "ctl-while",
        Sloppy,
        "function f(a) { while (a) { a--; if (a == 3) continue; if (a == 1) break; } }",
    ),
    (
        "ctl-do-while",
        Sloppy,
        "function f(a) { do { a--; } while (a > 0); }",
    ),
    (
        "ctl-for",
        Sloppy,
        "function f() { var s = 0; for (var i = 0; i < 10; i++) s += i; for (;;) break; return s; }",
    ),
    (
        "ctl-for-let-closure",
        Sloppy,
        "function f() { var r = []; for (let i = 0; i < 3; i++) { r.push(() => i); if (i) continue; } return r; }",
    ),
    (
        "ctl-labels",
        Sloppy,
        "function f(a) { outer: for (var i = 0; i < 3; i++) { inner: for (;;) { if (a) continue outer; break outer; } } l: { if (a) break l; a = 1; } }",
    ),
    (
        "ctl-switch",
        Sloppy,
        "function f(a) { switch (a) { case 1: return 'one'; default: a = 0; case 2: { break; } case 3: let z = 3; (() => z)(); } return a; }",
    ),
    (
        "ctl-switch-far",
        Sloppy,
        "function f(a, g) { switch (a) { case 0: g('0123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789'); case 1: return g; default: case 2: return a; } }",
    ),
    (
        "ctl-try-catch",
        Sloppy,
        "function f(g) { try { g(); } catch (e) { return e; } try { g(); } catch { } try { g(); } catch ({message}) { return message; } }",
    ),
    (
        "ctl-try-finally",
        Sloppy,
        "function f(g) { try { return g(); } finally { g(); } }",
    ),
    (
        "ctl-finally-break",
        Sloppy,
        "function f(g) { for (;;) { try { if (g()) break; continue; } finally { g(); } } }",
    ),
    (
        "ctl-finally-nested",
        Sloppy,
        "function f(g) { try { try { return 1; } finally { g(); } } finally { g(); } }",
    ),
    (
        "ctl-finally-context",
        Sloppy,
        "function f(g) { try { let x = 1; g(() => x); return x; } finally { g(); } }",
    ),
    (
        "ctl-throw",
        Sloppy,
        "function f(e) { throw e; } function g() { throw new Error('x'); }",
    ),
    ("ctl-debugger", Sloppy, "debugger;"),
    // ---- calls ----
    (
        "call-forms",
        Sloppy,
        "var f, o, k, a; f(); f(1); f(1, 2); f(1, 2, 3); o.m(); o.m(1); o.m(1, 2); o.m(1, 2, 3); o[k](a); (0, o.m)(); (o.m)();",
    ),
    (
        "call-spread",
        Sloppy,
        "var f, o, a; f(...a); f(1, ...a); f(...a, 1); o.m(...a); new f(...a); new f(...a, 2);",
    ),
    (
        "call-new",
        Sloppy,
        "var C, a; new C; new C(); new C(1, a); new new C()();",
    ),
    (
        "call-optional",
        Sloppy,
        "var o, f; o?.a; o?.[0]; o?.a.b; o?.m(); o.m?.(); f?.(); o?.a?.b?.(); (o?.a).b;",
    ),
    (
        "call-optional-paren",
        Sloppy,
        "var o; (o?.m)(); (o?.a[0])(1); (o?.m)`x`; (o?.m)?.();",
    ),
    (
        "call-eval",
        Sloppy,
        "function f(x) { return eval(x); } function g() { return eval(); } var e = eval; e('1');",
    ),
    // ---- iteration ----
    (
        "iter-for-in",
        Sloppy,
        "function f(o) { var r = []; for (var k in o) r.push(k); for (let j in o) (() => j)(); for (o.p in o) ; }",
    ),
    (
        "iter-for-in-annex-b",
        Sloppy,
        "function f(o) { for (var k = 1 in o) ; return k; }",
    ),
    (
        "iter-for-of",
        Sloppy,
        "function f(a) { var s = 0; for (const x of a) s += x; return s; }",
    ),
    (
        "iter-for-of-break",
        Sloppy,
        "function f(a) { for (let x of a) { if (x) break; (() => x)(); } }",
    ),
    (
        "iter-for-of-pattern",
        Sloppy,
        "function f(a) { for (const [k, v] of a) ; for ({x: a.y} of a) ; }",
    ),
    (
        "iter-for-of-return",
        Sloppy,
        "function f(a) { for (var x of a) return x; }",
    ),
    // ---- destructuring ----
    (
        "pat-object",
        Sloppy,
        "function f(o) { var {a, b: c, ['d']: e = 1, ...rest} = o; let {} = o; return [a, c, e, rest]; }",
    ),
    (
        "pat-array",
        Sloppy,
        "function f(a) { let [x, , y = 2, ...z] = a; const [] = a; return [x, y, z]; }",
    ),
    (
        "pat-nested",
        Sloppy,
        "function f(o) { const {a: [b, {c}], d: {e: [f] = []} = {}} = o; return b + c + f; }",
    ),
    (
        "pat-assign",
        Sloppy,
        "var a, b, o; [a, b] = [b, a]; ({a, b: o.x, ...o.y} = o); [o[0], ...o.z] = a;",
    ),
    (
        "pat-default-name",
        Sloppy,
        "var {f = function() {}} = {}; var [g = () => 1] = [];",
    ),
    // ---- classes ----
    (
        "class-base",
        Sloppy,
        "class A { constructor(x) { this.x = x; } m() { return this.x; } static s() { return 1; } get g() { return 1; } set g(v) {} static get sg() {} }",
    ),
    (
        "class-derived",
        Sloppy,
        "class A {} class B extends A { constructor() { super(1); this.y = 2; } m() { return super.m(); } }",
    ),
    (
        "class-default-ctor",
        Sloppy,
        "class A {} class B extends A {} var C = class {}; var D = class extends A {};",
    ),
    (
        "class-expression-name",
        Sloppy,
        "var C = class Inner { m() { return Inner; } }; var D = class { static n() { return D; } };",
    ),
    (
        "class-computed",
        Sloppy,
        "var k; class A { [k]() {} static [k + 1]() {} get [k]() {} 'str'() {} 1() {} }",
    ),
    (
        "class-super-arrow",
        Sloppy,
        "class A extends Object { constructor() { var f = () => super(); f(); } m() { return () => super.m(); } }",
    ),
    (
        "class-captured",
        Sloppy,
        "class A { m() { return () => A; } }",
    ),
    // ---- class fields and private names (P2-CLS-CG) ----
    (
        "class-field-public",
        Sloppy,
        "class A { x = 1; y; 'z' = () => 1; 1 = function() {}; 1.5 = 2; static s = this; }",
    ),
    (
        "class-field-computed",
        Sloppy,
        "var k; class A { [k] = 1; static [k + 1] = function() {}; [k]() {} [k + 2]; }",
    ),
    (
        "class-field-ctor",
        Sloppy,
        "class A { x = 1; constructor(a = this.x) { this.a = a; } } class B { y = () => this; }",
    ),
    (
        "class-field-derived",
        Sloppy,
        "class A {} class B extends A { x = 1; constructor() { super(); } } class C extends A { y = super.constructor; } class D extends A { z; constructor() { var f = () => super(); f(); } }",
    ),
    (
        "class-field-static-block",
        Sloppy,
        "class A { static x = 1; static { var y = this.x; function f() { return y; } let z = f; } static w = A; }",
    ),
    (
        "class-private-field",
        Sloppy,
        "class A { #x = 1; static #s; get() { return this.#x; } set(v) { this.#x = v; this.#x += 1; this.#x++; [this.#x] = [v]; } has(o) { return #x in o && #s in A; } opt(o) { return o?.#x; } call() { return this.#x(); } }",
    ),
    (
        "class-private-method",
        Sloppy,
        "class A { #m() { return 1; } static #s() { return super.x; } get #a() { return 1; } set #a(v) {} set #w(v) {} t(o) { return [o.#m(), A.#s(), o.#a, #m in o, o?.#m, #a in o]; } }",
    ),
    (
        "class-private-assign",
        Sloppy,
        "class A { #m() {} get #a() { return 1; } set #a(v) {} get #g() {} t(o, v) { o.#a = v; o.#a += 1; o.#a++; [o.#a] = [v]; o.#m = v; return o.#g = v; } }",
    ),
    // ABI 5 id 44: a class under a computed key is named by SetFunctionName (M2-P2-C2-DEFER).
    (
        "class-computed-name",
        Sloppy,
        "var k = Symbol('s'); var o = { [k]: class {}, ['x' + 1]: class { static y = this.name; } };",
    ),
    (
        "class-private-generator",
        Sloppy,
        "class A { *#g() { yield 1; } static *#h() {} t() { return this.#g(); } }",
    ),
    // ---- modules ----
    (
        "module-basic",
        Module,
        "import a, {b as c} from 'x'; export let d = a + c; export function e() { return d; } export default 1;",
    ),
    (
        "module-import-meta",
        Module,
        "export const m = import.meta; function f() { return () => import.meta.url; }",
    ),
    (
        "module-default-fn",
        Module,
        "export default function () { return 1; }",
    ),
    (
        "module-default-class",
        Module,
        "export default class { m() {} }",
    ),
    (
        "module-captured",
        Module,
        "let x = 1; export const y = () => x; x = 2;",
    ),
    // ABI 5 section 5: requests (deduplicated, attributes sorted), imports, local exports,
    // indirect exports (a re-exported import, `export { a } from`, `export * as`), star
    // exports.
    (
        "module-records",
        Module,
        "import d, { a as b, 'x-y' as c } from './m.js';\nimport * as ns from './m.js';\nimport './side.js';\nexport { b as bb, ns, v as 'v-v' };\nexport { q, default as r } from './q.js' with { type: 'json', mode: 'x' };\nexport * from './s.js';\nexport * as all from './m.js';\nexport var v = 1, { w } = {};\nexport default function () {}",
    ),
    // M3-P3 IMPORT-TLA: `import()` (id 43) with and without options, in a module and in a
    // nested function; a top-level `await` and `for await` (suspend ids after 1, the
    // Promise handler, AsyncFunctionResolve at the end).
    (
        "module-import-call",
        Module,
        "export const p = import('./a.js'); function f(s, o) { return import(s, o); }",
    ),
    (
        "module-tla",
        Module,
        "import { a } from './a.js'; export let x = await a; for await (const y of [x]) x = y; export function f() { return x; }",
    ),
    // ---- generators (M2-P1-GEN-CG) ----
    (
        "gen-basic",
        Sloppy,
        "function* g(a) { var x = yield a; yield; return x + new.target; } var e = function* () {}; ({ *m() { yield this; } });",
    ),
    (
        "gen-finally",
        Sloppy,
        "function* g(f) { try { yield 1; } catch (e) { yield e; } finally { f(); } return 2; }",
    ),
    (
        "gen-for-of",
        Sloppy,
        "function* g(xs) { for (const x of xs) { yield () => x; } }",
    ),
    (
        "gen-labeled-nested-loop",
        Sloppy,
        "function* g(n) { outer: for (let i = 0; i < n; i++) { let f = () => i; while (true) { if (yield f) continue outer; break outer; } } }",
    ),
    (
        "gen-yield-star",
        Strict,
        "function* g(it) { var r = yield* it; return r; }",
    ),
    // ---- async functions (M3-P1 ASYNC, async_fn.rs) ----
    (
        "async-basic",
        Strict,
        "async function f(a) { var b = await a; return b + 1; }",
    ),
    ("async-no-await", Strict, "async function f() { return 1; }"),
    (
        "async-arrow",
        Strict,
        "var f = async (a, b = 2) => a + await b; var g = async () => { await 0; };",
    ),
    (
        "async-try-finally",
        Strict,
        "async function f(p) { try { return await p; } catch (e) { await e; } finally { await 0; } }",
    ),
    (
        "async-method",
        Strict,
        "var o = { async m() { return await this.x; } }; class C { static async #s() { await 1; } async m(x) { return super.m(await x); } }",
    ),
    // ---- async generators and `for await` (M3-P2 ASYNCGEN, async_gen.rs) ----
    (
        "async-gen-basic",
        Strict,
        "async function* g(a) { var b = yield a; await b; return b; }",
    ),
    (
        "async-gen-return",
        Strict,
        "async function* g(p) { try { yield 1; return p; } finally { return; } }",
    ),
    (
        "async-gen-yield-star",
        Strict,
        "async function* g(it) { var r = yield* it; return r; }",
    ),
    (
        "async-gen-for-await",
        Strict,
        "async function f(xs) { for await (const x of xs) { if (x) break; } } async function* g(xs) { for await (var x of xs) yield x; }",
    ),
    // ---- ABI 5 mapped-parameter list and PARAMETER_ENV (P0-D16, P0-D5) ----
    (
        "fn-mapped-arguments",
        Sloppy,
        "function f(a, b, a) { arguments; return () => b; } function g(x, y) { 'use strict'; arguments; }",
    ),
    (
        "fn-params-eval",
        Sloppy,
        "function f(a = 1, b = eval('var a = 2')) { return a; } function g({ a }) { eval('var a'); }",
    ),
    // ---- strict and misc ----
    (
        "strict-script",
        Strict,
        "var a = 1; a = 2; function f() { return this; }",
    ),
    (
        "misc-positions",
        Sloppy,
        "var o;\no.a.b.c;\no.m(\n1);\nnew o.C();\n",
    ),
];

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/bytecodegen/golden")
}

fn compile_case(mode: Mode, src: &str) -> Result<VerifiedUnit, CodegenError> {
    compile(src, mode.opts(), super::CompileOptions::default())
}

fn render(name: &str, mode: Mode, src: &str) -> String {
    let mut out = String::new();
    let mode_name = match mode {
        Sloppy => "script (sloppy)",
        Strict => "script (strict)",
        Module => "module",
    };
    writeln!(out, "# {name}: {mode_name}").unwrap();
    for line in src.lines() {
        writeln!(out, "# | {line}").unwrap();
    }
    match compile_case(mode, src) {
        Ok(unit) => out.push_str(&ep9_bytecode::disassemble(unit.unit())),
        Err(e) => writeln!(out, "ERROR: {e}").unwrap(),
    }
    out
}

/// The buffers go from one unit to the next one on a thread ([`super::regopt::Scratch::keep`]): no
/// unit shows what came before it. Among them: texts with an error, and one whose buffers are too
/// large to be kept.
#[test]
fn a_unit_does_not_depend_on_the_one_before() {
    let large = format!(
        "function f(a) {{ {} }}",
        "a.b = a.c(1, 'd') + 2n;".repeat(4_000)
    );
    let more = [
        "var let = 1; (",
        "with (a) { b }",
        large.as_str(),
        "1n; 2n; 'd'; a.b",
    ];
    let texts: Vec<(SourceOpts, &str)> = CASES
        .iter()
        .map(|&(_, mode, text)| (mode.opts(), text))
        .chain(more.map(|text| (Sloppy.opts(), text)))
        .collect();
    let unit = |&(opts, text): &(SourceOpts, &str)| {
        let unit = compile(text, opts, super::CompileOptions::default());
        unit.map(|unit| unit.to_bytes()).map_err(|e| e.to_string())
    };
    // The worker of a new thread has no buffers.
    let alone: Vec<_> = std::thread::scope(|s| {
        let threads = texts.iter().map(|t| s.spawn(move || unit(t)).join());
        threads.collect::<Result<_, _>>().expect("no panic")
    });
    for round in 0..2 {
        for (i, text) in texts.iter().enumerate() {
            assert_eq!(
                unit(text),
                alone[i],
                "round {round}: {}",
                &text.1[..text.1.len().min(80)]
            );
        }
    }
    for (i, text) in texts.iter().enumerate().rev() {
        assert_eq!(unit(text), alone[i], "{}", &text.1[..text.1.len().min(80)]);
    }
}

/// Every case matches its golden file (or writes it with `EP9_BLESS=1`).
#[test]
fn golden_disassembly() {
    let bless = std::env::var_os("EP9_BLESS").is_some();
    let dir = golden_dir();
    if bless {
        std::fs::create_dir_all(&dir).unwrap();
    }
    let mut failures = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for &(name, mode, src) in CASES {
        assert!(names.insert(name), "duplicate case {name}");
        let text = render(name, mode, src);
        assert!(!text.contains("ERROR:"), "{name} does not compile:\n{text}");
        let path = dir.join(format!("{name}.txt"));
        if bless {
            std::fs::write(&path, &text).unwrap();
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(expected) if expected == text => {}
            Ok(_) => failures.push(format!("{name}: differs (EP9_BLESS=1 to update)")),
            Err(_) => failures.push(format!("{name}: no golden file (EP9_BLESS=1 to create)")),
        }
    }
    if !bless {
        // No stale golden files.
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if let Some(stem) = file.strip_suffix(".txt")
                && !names.contains(stem)
            {
                failures.push(format!("{file}: stale golden file"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- The register optimizer (regopt.rs) ----

/// The binding loads and stores of one function, sorted (H24 R4, V12-D46): `Ldar` from a
/// parameter or a named local ("load"), `Mov` from one ("copy"), every write of one
/// ("store"), and every context, global, lookup and module variable access (opcode and its
/// operands other than registers).
pub(crate) fn binding_accesses(f: &ep9_bytecode::Function, named: u32) -> Vec<String> {
    use ep9_bytecode::{OperandKind as K, Register};
    let binding =
        |r: Register| r.parameter_index().is_some() || r.local_index().is_some_and(|i| i < named);
    let reg = |v: i64| Register::from_operand(v as i32);
    let mut out = Vec::new();
    for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
        let insn = insn.expect("verified code decodes");
        let info = insn.opcode.info();
        let op = insn.opcode;
        let name = format!("{op:?}");
        let variable = name.contains("ContextSlot")
            || name.contains("Global")
            || name.contains("LookupSlot")
            || name.contains("ModuleVariable");
        if variable {
            let kind = if name.starts_with("Lda") {
                "load"
            } else {
                "store"
            };
            let mut text = format!("{kind} {name}");
            for (k, spec) in info.operands.iter().enumerate() {
                if !spec.kind.is_register() && spec.kind != K::Slot {
                    write!(text, " {}", insn.operand(k)).unwrap();
                }
            }
            out.push(text);
        }
        if op == Opcode::Ldar && binding(reg(insn.operand(0))) {
            out.push(format!("load {}", reg(insn.operand(0))));
        }
        if op == Opcode::Mov && binding(reg(insn.operand(0))) {
            out.push(format!("copy {}", reg(insn.operand(0))));
        }
        for (k, spec) in info.operands.iter().enumerate() {
            let n = match spec.kind {
                K::RegOut | K::RegInOut => 1,
                K::RegOutList => insn.operand(k + 1),
                K::RegOutPair => 2,
                K::RegOutTriple => 3,
                _ => 0,
            };
            for i in 0..n {
                let r = reg(insn.operand(k) + i);
                if binding(r) {
                    out.push(format!("store {r}"));
                }
            }
        }
    }
    out.sort();
    out
}

/// The instructions other than `Ldar`, `Star` and `Mov`, with their operands other than
/// registers, in order: the register optimizer adds and drops only transfers.
fn non_transfers(f: &ep9_bytecode::Function) -> Vec<String> {
    let mut out = Vec::new();
    for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
        let insn = insn.expect("verified code decodes");
        if matches!(insn.opcode, Opcode::Ldar | Opcode::Star | Opcode::Mov) {
            continue;
        }
        let info = insn.opcode.info();
        let mut text = format!("{:?}", insn.opcode);
        for (k, spec) in info.operands.iter().enumerate() {
            let jump = matches!(
                spec.kind,
                ep9_bytecode::OperandKind::JumpFwd | ep9_bytecode::OperandKind::JumpBack
            );
            if !spec.kind.is_register() && !jump {
                write!(text, " {}", insn.operand(k)).unwrap();
            }
        }
        out.push(text);
    }
    out
}

/// The statement positions of a function (source offsets, in order; H24 R5).
fn statement_positions(f: &ep9_bytecode::Function) -> Vec<u32> {
    f.positions
        .iter()
        .filter(|p| p.is_statement)
        .map(|p| p.source_offset)
        .collect()
}

/// Guard v2 (LDAR-ELIDE): the same number of statement entries, and each optimized one has the
/// plain statement offset or the offset of a plain entry before the next plain statement entry.
fn statements_moved_inside(fp: &ep9_bytecode::Function, fo: &ep9_bytecode::Function) -> bool {
    let sp: Vec<usize> = (0..fp.positions.len())
        .filter(|&k| fp.positions[k].is_statement)
        .collect();
    let so = statement_positions(fo);
    sp.len() == so.len()
        && sp.iter().zip(&so).enumerate().all(|(n, (&k, &o))| {
            let end = sp.get(n + 1).copied().unwrap_or(fp.positions.len());
            fp.positions[k..end].iter().any(|e| e.source_offset == o)
        })
}

/// Constants equal, except jump tables (they hold code offsets).
fn same_constants(a: &[ep9_bytecode::Constant], b: &[ep9_bytecode::Constant]) -> bool {
    use ep9_bytecode::Constant;
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (Constant::JumpTable(p), Constant::JumpTable(q)) => p.len() == q.len(),
            _ => x == y,
        })
}

/// The checks of one source text (guard v2: plain against the merged mode): the plain and the
/// optimized unit have the same binding loads and stores, except the dead loads that T1 proves
/// (H24 R4), the same other instructions in the same order, the same statement entries, each
/// inside its statement (H24 R5), and the same side tables except code offsets.
pub(crate) fn regopt_differences(src: &str, opts: SourceOpts) -> Vec<String> {
    let (plain, opt, named) = match super::compile_both(src, opts) {
        Ok(t) => t,
        Err(e) => return vec![format!("compile: {e}")],
    };
    // STAR-DST (rule O13): the optimized unit through the expansion, so a fused instruction
    // equals its pair (the default fuses the set; the expansion gives each pair back).
    let (plain, opt) = (
        star_dst_expand_unit(plain.unit()),
        star_dst_expand_unit(opt.unit()),
    );
    let (p, o) = (&plain, &opt);
    let mut out = Vec::new();
    // Guard v2 (LDAR-ELIDE, M11-P0): plain against the merged mode. A binding load may be
    // missing only if T1 (arm 0 against the merged mode) proves it dead, and a statement entry
    // may move inside its statement.
    let t1 = ldar_elision_differences(src, opts, super::regopt::DEFAULT);
    out.extend(t1.differences.iter().map(|d| format!("LDAR-ELIDE T1: {d}")));
    for (i, (fp, fo)) in p.functions.iter().zip(&o.functions).enumerate() {
        let n = named[i];
        let mut dead: Vec<String> = t1.dropped.get(i).cloned().unwrap_or_default();
        let (ap, ao) = (binding_accesses(fp, n), binding_accesses(fo, n));
        // Stores and variable accesses are the same.
        let fixed = |v: &[String]| -> Vec<String> {
            v.iter()
                .filter(|a| !a.starts_with("load r") && !a.starts_with("load a"))
                .filter(|a| !a.starts_with("copy "))
                .cloned()
                .collect()
        };
        if fixed(&ap) != fixed(&ao) {
            out.push(format!(
                "f{i}: binding stores or variable accesses differ (H24 R4)"
            ));
        }
        // Each `Mov` from a binding, and each `Ldar` from one that T1 does not prove dead, stays
        // (regopt O2). The optimizer may add more: it reads a binding that holds a temporary's
        // value (O4, O5).
        let mut extra: Vec<&String> = ao.iter().collect();
        for a in ap
            .iter()
            .filter(|a| !fixed(std::slice::from_ref(a)).contains(a))
        {
            match extra.iter().position(|x| *x == a) {
                Some(at) => {
                    extra.remove(at);
                }
                None => match dead.iter().position(|x| x == a) {
                    // T1 proved this load dead (LDAR-ELIDE O2).
                    Some(at) => {
                        dead.remove(at);
                    }
                    None => out.push(format!("f{i}: a binding load is gone (H24 R4): {a}")),
                },
            }
        }
        if non_transfers(fp) != non_transfers(fo) {
            out.push(format!("f{i}: instructions other than transfers differ"));
        }
        if !statements_moved_inside(fp, fo) {
            out.push(format!("f{i}: statement positions differ (guard v2)"));
        }
        if fp.register_count != fo.register_count
            || !same_constants(&fp.constants, &fo.constants)
            || fp.feedback_slots != fo.feedback_slots
            || fp.handlers.len() != fo.handlers.len()
        {
            out.push(format!("f{i}: frame size or side tables differ"));
        }
        let count =
            |f: &ep9_bytecode::Function| ep9_bytecode::Instructions::new(&f.bytecode).count();
        if count(fo) > count(fp) {
            out.push(format!(
                "f{i}: more instructions ({} > {})",
                count(fo),
                count(fp)
            ));
        }
    }
    if p.functions.len() != o.functions.len() {
        out.push("function counts differ".into());
    }
    out
}

/// V12-D46 guard, v2 (guard v2: plain against the merged mode, M11-P0): every golden case (the
/// H24 R4 goldens among them, for example `var-closure` and `assign-const`) keeps every binding
/// store and every binding load whose value is read with the register optimizer, and the
/// optimizer changes only transfers.
#[test]
fn register_optimizer_keeps_binding_loads_and_stores() {
    let mut failures = Vec::new();
    for &(name, mode, src) in CASES {
        for d in regopt_differences(src, mode.opts()) {
            failures.push(format!("{name}: {d}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The optimizer drops transfers between temporaries: `this.a` reads the receiver directly,
/// `--n >= 0` reads `n` directly, and `a[i++]` reads `a` directly.
#[test]
fn register_optimizer_drops_temporary_transfers() {
    let count = |src: &str, regopt: bool| {
        let (plain, opt, _) =
            super::compile_both(src, SourceOpts::script(Strictness::Sloppy)).expect("compiles");
        let u = if regopt { opt } else { plain };
        ep9_bytecode::Instructions::new(&u.unit().functions[1].bytecode)
            .filter(|i| {
                matches!(
                    i.as_ref().unwrap().opcode,
                    Opcode::Ldar | Opcode::Star | Opcode::Mov
                )
            })
            .count()
    };
    for src in [
        "function f() { return this.a + this.b; }",
        "function f(n) { var c = 0; while (--n >= 0) c++; return c; }",
        "function f(a, i) { return a[i++]; }",
    ] {
        let (before, after) = (count(src, false), count(src, true));
        assert!(after < before, "{src}: {before} -> {after} transfers");
    }
}

/// G4 hazard (`bytecodegen/mod.rs` G4): in `a + (a = 1)` the left operand keeps the old value.
/// The store to `a` first saves the old value in the temporary (regopt O5), so `Add` reads
/// the temporary, not `a`.
#[test]
fn register_optimizer_keeps_the_g4_hazard() {
    let unit = compile_script("function f(a) { return a + (a = 1); }", Strictness::Sloppy)
        .expect("compiles");
    let text = ep9_bytecode::disassemble(unit.unit());
    let f1 = text.split("function f1").nth(1).expect("f1");
    let lines: Vec<&str> = f1.lines().filter(|l| l.contains("    ")).collect();
    let pos = |needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no {needle} in\n{f1}"))
    };
    let save = pos("Mov a0, r0");
    let store = pos("Star a0");
    let add = pos("Add r0");
    assert!(save < store && store < add, "{f1}");
}

/// Every golden case gives the same bytes twice (two threads).
#[test]
fn golden_cases_are_deterministic() {
    for &(name, mode, src) in CASES {
        match check_determinism(src, mode.opts()) {
            Ok(Determinism::Same(_)) => {}
            other => panic!("{name}: {other:?}"),
        }
    }
}

/// CX-ABI1: a serialized unit whose function makes a mapped arguments object with formal
/// parameters but carries no mapped-parameter list does not load (the verifier rejects it).
#[test]
fn loader_rejects_mapped_arguments_without_a_list() {
    use ep9_bytecode::{CompiledUnit, LoadError, VerifyError, VerifyErrorKind};
    let unit = compile_case(Sloppy, "function f(a) { return arguments; }").unwrap();
    let mut u = unit.unit().clone();
    assert!(u.functions[1].mapped_parameters.is_some());
    assert!(CompiledUnit::from_bytes(&u.to_bytes()).is_ok());
    u.functions[1].mapped_parameters = None;
    match CompiledUnit::from_bytes(&u.to_bytes()) {
        Err(LoadError::Verify(VerifyError {
            kind: VerifyErrorKind::MappedParameters("CreateMappedArguments without a list"),
            function: Some(1),
            ..
        })) => {}
        other => panic!("{other:?}"),
    }
}

/// Instructions that may throw only on allocation failure: no own position needed.
fn allocation_only(op: Opcode) -> bool {
    matches!(
        op,
        Opcode::CreateClosure
            | Opcode::CreateFunctionContext
            | Opcode::CreateBlockContext
            | Opcode::CreateCatchContext
            | Opcode::CreateEvalContext
            | Opcode::CreateWithContext
            | Opcode::CreateMappedArguments
            | Opcode::CreateUnmappedArguments
            | Opcode::CreateRestParameter
            | Opcode::CreateArrayLiteral
            | Opcode::CreateEmptyArrayLiteral
            | Opcode::CreateObjectLiteral
            | Opcode::CreateEmptyObjectLiteral
            | Opcode::CreateRegExpLiteral
            | Opcode::GetTemplateObject
    )
}

/// Throwing instructions of `unit` without their own position entry (G10).
pub(crate) fn unpositioned_throws(unit: &VerifiedUnit) -> Vec<String> {
    let unit = unit.unit();
    let mut out = Vec::new();
    for (fi, f) in unit.functions.iter().enumerate() {
        let positioned: std::collections::BTreeSet<u32> =
            f.positions.iter().map(|p| p.bytecode_offset).collect();
        for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
            let insn = insn.expect("verified code decodes");
            let info = insn.opcode.info();
            if info.flags.contains(OpcodeFlags::THROWS)
                && !allocation_only(insn.opcode)
                && !positioned.contains(&insn.offset)
            {
                out.push(format!("f{fi} @{} {:?}", insn.offset, insn.opcode));
            }
        }
    }
    out
}

/// G10: every instruction that can throw (other than an allocation) has a position entry.
#[test]
fn throwing_instructions_have_positions() {
    let mut missing = Vec::new();
    for &(name, mode, src) in CASES {
        let unit = compile_case(mode, src).unwrap();
        for m in unpositioned_throws(&unit) {
            missing.push(format!("{name}: {m}"));
        }
    }
    assert!(
        missing.is_empty(),
        "{} missing:\n{}",
        missing.len(),
        missing.join("\n")
    );
}

/// A part of a statement whose value nobody reads, and a test, give fewer instructions than a
/// value, but an error in them has the same place: the source offset of the first instruction of
/// this opcode is at the `@` (`FnGen::expr_unused`, `Leaf`, X4).
#[test]
fn errors_keep_their_place_in_effects_and_tests() {
    use Opcode::LdaGlobalInsideTypeof as TypeofGlobal;
    use Opcode::{GetNamedProperty, Inc, LdaGlobal, StaGlobal, ToNumeric};
    let cases: &[(Opcode, &str)] = &[
        // No value, but the position of the value: the `(`.
        (StaGlobal, "a && @(g = 1);"),
        (StaGlobal, "a ? @(g = 1) : 0;"),
        (StaGlobal, "@(g = 1) || a;"),
        (StaGlobal, "!@(g = 1) || a;"),
        (StaGlobal, "a && (@(g = 1) || (null ?? a));"),
        (StaGlobal, "a && (a, @(g = 1));"),
        (StaGlobal, "if (a, @(g = 1)) a;"),
        (StaGlobal, "return a ? @(g = 1) : 2;"),
        (StaGlobal, "a && @++g;"),
        (ToNumeric, "a && @(b++);"),
        (Inc, "a && @b++;"),
        // A whole statement and a test: the start without the `(`.
        (StaGlobal, "(@g = 1);"),
        (StaGlobal, "a, @g = 1;"),
        (StaGlobal, "if (a && (@g = 1)) a;"),
        (StaGlobal, "++@g;"),
        // The first instruction of a statement has the position of the statement.
        (LdaGlobal, "true && @nope;"),
        (LdaGlobal, "false || @nope;"),
        (LdaGlobal, "null == @nope;"),
        (GetNamedProperty, "1 < b.@x;"),
        (LdaGlobal, "@return nope ? 1 : 2;"),
        // So a test of a literal writes one if the same statement goes on (`keep_statement_start`).
        (LdaGlobal, "if (!1 || @nope) a;"),
        (LdaGlobal, "if (!0 && !!1 && @nope) a;"),
        (LdaGlobal, "if (0 || @nope) a;"),
        (LdaGlobal, "if (!(false || @nope)) a;"),
        (LdaGlobal, "if (('a' && @nope) || b) a;"),
        (LdaGlobal, "while (!0 && @nope) a;"),
        (LdaGlobal, "do a; while (!null && @nope);"),
        (LdaGlobal, "for (; !0 && @nope; ) a;"),
        (LdaGlobal, "for (; !0; @nope) {}"),
        (LdaGlobal, "for (; true; @nope) ;"),
        (LdaGlobal, "for (;; @nope) ;"),
        (LdaGlobal, "!0 && @nope;"),
        // The taken side of `!0 ? x : y` too; V8 names the statement there. A test that is false jumps.
        (LdaGlobal, "!0 ? @nope : a;"),
        (LdaGlobal, "('a') ? @nope : a;"),
        (LdaGlobal, "return !0 ? @nope : a;"),
        (LdaGlobal, "while (!0 ? @nope : 1) a;"),
        (LdaGlobal, "true ? !!1 ? @nope : a : b;"),
        (LdaGlobal, "!1 ? a : @nope;"),
        // But `true` and `!false` never wrote a test.
        (LdaGlobal, "@true ? nope : a;"),
        (LdaGlobal, "@return !(!true) ? nope : a;"),
        // An `if` that writes nothing, before a condition that is no statement of its own.
        (LdaGlobal, "do { if (!0) {} } while (@nope);"),
        (LdaGlobal, "do { @if (true) {} } while (nope);"),
        (LdaGlobal, "a = (!1 || @nope) ? 1 : 2;"),
        (GetNamedProperty, "if (!0 && b.@x) a;"),
        // `typeof` of a script-level `let`, which has no position of its own: the start of the
        // side of the compare that the literal stands before, else the start of the compare.
        (TypeofGlobal, "a && ('undefined' == @typeof x);"),
        (TypeofGlobal, "if (a && 'undefined' != @typeof x) a;"),
        (TypeofGlobal, "if (a && 'number' === @(typeof x)) a;"),
        (TypeofGlobal, "a && @(typeof x == 'undefined');"),
        (TypeofGlobal, "if (a && @typeof x != 'undefined') a;"),
        (TypeofGlobal, "return [!@(typeof x == 'undefined')];"),
        (TypeofGlobal, "return [!('number' !== @typeof x)];"),
    ];
    for &(op, marked) in cases {
        let before = "'use strict'; let x; function f(a, b) { ";
        let want = before.len() + marked.find('@').unwrap();
        let src = format!("{before}{} }}", marked.replace('@', ""));
        let unit = compile_case(Sloppy, &src).unwrap();
        let f = &unit.unit().functions[1];
        let at = ep9_bytecode::Instructions::new(&f.bytecode)
            .map(|insn| insn.expect("verified code decodes"))
            .find(|insn| insn.opcode == op)
            .expect(marked)
            .offset;
        let entry = f.positions.iter().find(|p| p.bytecode_offset == at);
        let found = entry.map(|p| p.source_offset as usize);
        assert_eq!(found, Some(want), "{marked}");
    }
}

/// The load of `keep_statement_start` is only there if the statement goes on, or if it would write
/// nothing: a loop or a body behind a literal test pays nothing.
#[test]
fn a_literal_test_alone_writes_no_load() {
    for (src, loads) in [
        ("while (!0) a();", 0),
        ("while (true) a();", 0),
        ("for (; 1; ) a();", 0),
        ("for (; !0; a++) a();", 0),
        ("for (;; a++) {}", 1),
        ("if (!0) a();", 0),
        ("do a(); while (!0);", 0),
        ("while (!0 && a) a();", 1),
        ("if (!1 || !1 || a) a();", 1),
        ("if (a && !0) a();", 0),
        ("if (!0) {}", 1),
        ("!0 ? a() : 0;", 1),
        ("true ? a() : 0;", 0),
        ("!1 ? 0 : a();", 0),
    ] {
        let unit = compile_case(Sloppy, &format!("function f(a) {{ {src} }}")).unwrap();
        let code = &unit.unit().functions[1].bytecode;
        let n = ep9_bytecode::Instructions::new(code)
            .filter(|insn| insn.as_ref().expect("verified code decodes").opcode == Opcode::LdaTrue)
            .count();
        assert_eq!(n, loads, "{src}");
    }
}

/// An array literal with a spread writes `length` only if a hole can be its last place.
#[test]
fn a_spread_literal_writes_length_after_its_last_hole() {
    for (src, stores) in [
        ("[...a]", 0),
        ("[...a, 1]", 0),
        ("[1, , ...a]", 0),
        ("[...a, , 1, ...a]", 0),
        ("[...a, , ]", 1),
        ("[...a, , ...a]", 1),
        ("[...a, 1, , ...a, ...a]", 1),
    ] {
        let unit = compile_case(Sloppy, &format!("function f(a) {{ return {src}; }}")).unwrap();
        let code = &unit.unit().functions[1].bytecode;
        let n = ep9_bytecode::Instructions::new(code)
            .filter(|insn| {
                insn.as_ref().expect("verified code decodes").opcode == Opcode::SetNamedProperty
            })
            .count();
        assert_eq!(n, stores, "{src}");
    }
}

/// Every golden case has a consistent context chain (static check, see `ctx_check`).
#[test]
fn golden_cases_have_a_consistent_context_chain() {
    let mut errors = Vec::new();
    for &(name, mode, src) in CASES {
        let unit = compile_case(mode, src).unwrap();
        for e in super::ctx_check::context_errors(&unit) {
            errors.push(format!("{name}: {e}"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// The context check reads the 2 fused context loads (STAR-DST, rule O13): a 2-hop closure
/// case with the slot operand of its first `LdaContextSlotStar` and of its first
/// `LdaCurrentContextSlotStar` set to slot 5, which their target scopes (1 slot each) do not
/// have. `big` has 8 context slots, so the verifier keeps the unit; the check reports each.
#[test]
fn context_check_reads_the_fused_context_loads() {
    let src = "function big() { var v0 = 0, v1 = 1, v2 = 2, v3 = 3, v4 = 4, v5 = 5, v6 = 6, \
               v7 = 7; return function () { return v0 + v1 + v2 + v3 + v4 + v5 + v6 + v7; }; }\n\
               function outer() { var a = 1; function mid() { var m = 2; function deep() { \
               var w = 3; function z() { return w; } var t = a; var u = w; \
               return t + u + m + z(); } return deep; } return mid; }";
    let vu = compile_case(Sloppy, src).unwrap();
    assert!(super::ctx_check::context_errors(&vu).is_empty());
    let mut u = vu.unit().clone();
    let want = ep9_bytecode::UnitString::new("deep");
    let deep = (0..u.functions.len())
        .find(|&f| u.functions[f].name.is_some_and(|n| *u.string(n) == want))
        .expect("deep");
    let code = &mut u.functions[deep].bytecode;
    // (opcode, the byte offset of its slot operand)
    let mut patched = Vec::new();
    for (op, slot_at) in [
        (Opcode::LdaContextSlotStar, 2),
        (Opcode::LdaCurrentContextSlotStar, 1),
    ] {
        let at = ep9_bytecode::Instructions::new(code)
            .map(|i| i.expect("decodes"))
            .find(|i| i.opcode == op)
            .map(|i| i.offset)
            .unwrap_or_else(|| panic!("a {op:?} in deep"));
        let k = at as usize + slot_at;
        assert_eq!(code[k], 0, "{op:?}: slot 0 (a one-byte operand)");
        code[k] = 5;
        patched.push((op, at));
    }
    let vu = ep9_bytecode::verify(u).expect("slot 5 is in the verifier range");
    let errors = super::ctx_check::context_errors(&vu);
    for (op, at) in patched {
        let head = format!("f{deep} @{at} {op:?}: slot 5 not in scope");
        assert!(
            errors.iter().any(|e| e.starts_with(&head)),
            "{head}: {errors:?}"
        );
    }
    assert_eq!(errors.len(), 2, "{errors:?}");
}

/// IteratorClose with a throw completion keeps the original exception even when the
/// `return` lookup throws (ECMA-262 7.4.11 step 4): the lookup is under the handler that
/// ignores errors, like the call. With other completions the lookup errors propagate.
#[test]
fn iterator_close_on_a_throw_ignores_errors_of_the_return_lookup() {
    use ep9_bytecode::{Constant, HandlerKind, Instructions, UnitString};
    let name = UnitString::new("return");
    for src in ["for (var x of a) {}", "var [y] = a;", "[z] = a;"] {
        let unit = compile_case(Sloppy, src).unwrap();
        let (u, f) = (unit.unit(), &unit.unit().functions[0]);
        let lookups: Vec<u32> = Instructions::new(&f.bytecode)
            .map(|i| i.expect("verified code decodes"))
            .filter(|i| {
                i.opcode == Opcode::GetNamedProperty
                    && matches!(&f.constants[i.unsigned(1) as usize],
                        Constant::String(s) if u.strings[s.index()] == name)
            })
            .map(|i| i.offset)
            .collect();
        let caught = |at: &&u32| {
            f.handlers
                .iter()
                .any(|h| h.kind == HandlerKind::Caught && (h.start..h.end).contains(*at))
        };
        let ignored = lookups.iter().filter(caught).count();
        assert_eq!((ignored, lookups.len() - ignored), (1, 1), "{src}");
    }
}

/// A `super[k]` reference keeps the key value; GetValue and PutValue convert it (ECMA-262
/// SuperProperty evaluation). So `super[k] = v()` calls `v` before ToPropertyKey(k) (in
/// StoreToSuper), and a compound assignment or update converts once, before the read, and the
/// store reuses the key (GetValue step 3.c). node converts twice there; JSC and test262 once.
#[test]
fn super_keys_are_converted_by_get_value_and_put_value() {
    use ep9_bytecode::{Instructions, RuntimeId};
    let src = "({ a() { super[k] = v(); }, b() { super[k] += v(); }, c() { super[k]++; }, \
               d() { return super[k](v()); } });";
    let unit = compile_case(Sloppy, src).unwrap();
    let steps = |f: usize| -> Vec<&str> {
        Instructions::new(&unit.unit().functions[f].bytecode)
            .map(|i| i.expect("verified code decodes"))
            .filter_map(|i| match i.opcode {
                Opcode::ToName => Some("ToName"),
                Opcode::CallRuntime => match RuntimeId::from_u16(i.unsigned(0) as u16) {
                    Some(r @ (RuntimeId::LoadKeyedFromSuper | RuntimeId::StoreToSuper)) => {
                        Some(r.info().name)
                    }
                    _ => None,
                },
                op if op.info().flags.contains(OpcodeFlags::CALL) => Some("call"),
                _ => None,
            })
            .collect()
    };
    assert_eq!(steps(1), ["call", "StoreToSuper"]);
    assert_eq!(
        steps(2),
        ["ToName", "LoadKeyedFromSuper", "call", "StoreToSuper"]
    );
    assert_eq!(steps(3), ["ToName", "LoadKeyedFromSuper", "StoreToSuper"]);
    assert_eq!(steps(4), ["LoadKeyedFromSuper", "call", "call"]);
}

#[test]
fn entry_points() {
    assert!(compile_script("1", Strictness::Sloppy).is_ok());
    assert!(compile_module("export {}").is_ok());
    // Early errors come back as the front end reports them.
    match compile_script("let let = 1;", Strictness::Sloppy) {
        Err(CodegenError::Compile(e)) => assert!(e.as_syntax().is_some()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unsupported_constructs_name_the_feature() {
    for (src, feature) in [
        ("class A { accessor x = 1 }", "class auto-accessors"),
        ("class A { accessor #x }", "class auto-accessors"),
        ("import.source('x')", "import.source()"),
        ("import.defer('x')", "import.defer()"),
    ] {
        match compile_script(src, Strictness::Sloppy) {
            Err(CodegenError::Unsupported(u)) => assert_eq!(u.feature, feature, "{src}"),
            other => panic!("{src}: {other:?}"),
        }
    }
    // `import()` and top-level `await` compile (M3-P3 IMPORT-TLA): `await`, and `for await`
    // at a module top level (also labelled, and with an early exit), in script code a nested
    // `import()`.
    for src in [
        "await 1;",
        "for await (const x of y) ;",
        "let y = [];\n  for await (var x of y) { if (x) break; }",
        "label: for await (x of y) ;",
        "class C { [await 1]() {} static { var f = async () => await 2; } }",
        "export default await import('x', { with: { type: 'json' } });",
    ] {
        compile_module(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
    compile_script("function f() { return import('x'); }", Strictness::Sloppy)
        .expect("import() in a script");
    compile_module("async function f() { await 1; }").expect("an async function in a module");
}

/// Async generators in every form compile (M3-P2 ASYNCGEN): declarations, expressions,
/// object and class methods (static and private), nested `await`/`yield`/`yield*`, `for await`
/// in async functions and async generators, and a sloppy direct eval's declaration; the
/// suspend count check passes (AGF2).
#[test]
fn async_generators_compile_in_every_form() {
    for src in [
        "async function* g() {}",
        "(async function* () { yield 1; })",
        "({ async *m() { yield await 1; } })",
        "{ async function* g() { yield* [1]; } }",
        "class A { static async *m() { return 1; } async *#p() { yield; } }",
        "async function* g(a = 1, ...r) { for await (const x of r) yield x; return [await a]; }",
        "async function* g() { label: { try { yield 1; break label; } finally { await 2; return; } } }",
        "async function* g() { class C { [yield 1]() {} [await 2]() {} } return yield* g(); }",
        "async function* g() { (async () => await 1)(); function* s() { yield 1; } }",
        "async function f() { for await (var x of []) for await (var y of []) ; }",
        "eval('async function* g() { yield 1; }')",
    ] {
        compile_script(src, Strictness::Sloppy).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}

/// Async functions in every form compile (M3-P1 ASYNC): declarations, expressions, arrows,
/// object and class methods (static and private), a sloppy direct eval's declaration, and
/// `await` in nested positions; the suspend count matches the `await` nodes.
#[test]
fn async_functions_compile_in_every_form() {
    for src in [
        "async function f() {}",
        "(async function () { await 1; })",
        "(async () => 1)",
        "(async x => await x)",
        "({ async m() { await 1; } })",
        "class A { async m() {} static async s() { await 0; } async #p() { await 2; } }",
        "class A { x = async () => 1 }",
        "async function f(a = 1, ...r) { return [await a, ...r]; }",
        "async function f() { await (await 1); for (var i = 0; i < 2; i++) await i; }",
        "async function f() { class C { [await 1]() {} } return C; }",
        "async function f() { function g() { var await = 1; } (async () => await 2)(); }",
        "eval('async function f() { await 1; }')",
        "async function f() { label: { try { await 1; break label; } finally { await 2; } } }",
    ] {
        compile_script(src, Strictness::Sloppy).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}

#[test]
fn unsupported_reports_a_position() {
    let Err(CodegenError::Unsupported(u)) =
        compile_script("1;\n  import.source('x')", Strictness::Sloppy)
    else {
        panic!("expected Unsupported");
    };
    assert_eq!((u.position.line, u.position.column), (2, 3));
    assert_eq!(u.span.start, 5);
}

/// C6 (M2 P0): slot 0 of each sloppy-eval *function* var scope is `.eval_ext`. Script scope 0
/// (the global declarations) and the script context scope never get it: script-level eval vars
/// go to the global object.
#[test]
fn eval_ext_is_slot_0_of_sloppy_eval_function_var_scopes_only() {
    use ep9_bytecode::{EVAL_EXT_BINDING, ScopeFlags, ScopeKind, UnitString};
    let ext = UnitString::new(EVAL_EXT_BINDING);
    let names = |unit: &VerifiedUnit, s: usize| -> Vec<UnitString> {
        let u = unit.unit();
        u.scopes[s]
            .slots
            .iter()
            .map(|slot| u.string(slot.name).clone())
            .collect()
    };
    let has_ext = |unit: &VerifiedUnit| -> Vec<usize> {
        (0..unit.unit().scopes.len())
            .filter(|&s| names(unit, s).contains(&ext))
            .collect()
    };

    // Top-level sloppy eval: scope 0 and the script context scope (unit scope 1) have none.
    let top = compile_script("var y; eval('var x');", Strictness::Sloppy).unwrap();
    let u = top.unit();
    assert!(u.scopes[0].flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL));
    assert_eq!(
        u.scopes[1].kind,
        ScopeKind::Function,
        "script context scope"
    );
    assert!(
        !names(&top, 1).is_empty(),
        "the script context holds `this`"
    );
    assert_eq!(has_ext(&top), Vec::<usize>::new());

    // A function (and an arrow) with a sloppy direct eval: slot 0 of its var scope.
    for src in [
        "function f(a) { var b; eval('var x'); return b; }",
        "var g = (a) => eval('var x');",
        "function h(a = eval('var x')) { return a; }",
    ] {
        let unit = compile_script(src, Strictness::Sloppy).unwrap();
        let with = has_ext(&unit);
        assert_eq!(with.len(), 1, "{src}");
        let s = with[0];
        assert_eq!(names(&unit, s)[0], ext, "{src}: slot 0");
        let flags = unit.unit().scopes[s].flags;
        assert!(
            flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL)
                && flags.contains(ScopeFlags::NEEDS_CONTEXT),
            "{src}"
        );
        // Every other sloppy-eval scope is script scope 0.
        for (i, scope) in unit.unit().scopes.iter().enumerate() {
            if scope.flags.contains(ScopeFlags::CALLS_SLOPPY_EVAL) && i != s {
                assert_eq!(scope.kind, ScopeKind::Script, "{src}: scope {i}");
            }
        }
    }

    // Strict eval cannot add vars: no binding.
    let strict = compile_script("function f() { eval('var x'); }", Strictness::Strict).unwrap();
    assert_eq!(has_ext(&strict), Vec::<usize>::new());
}

/// `compile_function_ctor` (P3-FNCTOR) gives units with a consistent context chain and
/// positions on every throwing instruction, like the golden cases. (`compile_eval` is
/// P2-EVAL-FE's: its tests are in `eval.rs`, D3; the Function() tests are in `function_ctor.rs`.)
#[test]
fn function_ctor_units_pass_the_golden_checks() {
    use ep9_bytecode::FunctionCtorKind as K;
    for (kind, params, body) in [
        (K::Normal, "a, b = a", "return a + b"),
        (K::Normal, "", "var x = 1; return function () { return x; }"),
        (K::Normal, "a", "with (a) { return b; }"),
        (K::Normal, "", "return eval('1')"),
        (K::Generator, "a", "yield a; yield* [a];"),
    ] {
        let unit =
            crate::compile_function_ctor(kind, params, body, super::CompileOptions::default())
                .unwrap();
        let errors = super::ctx_check::context_errors(&unit);
        assert!(errors.is_empty(), "{body}: {}", errors.join("\n"));
        let missing = unpositioned_throws(&unit);
        assert!(missing.is_empty(), "{body}: {missing:?}");
    }
}

/// D2 (P2-CLS-CG): the synthetic class bindings (brands, accessor setters, computed field
/// keys) are `PrivateName` bindings with names no source can spell, declared in the class
/// scope, and the scope pass puts them in the class context (codegen finds them by name).
#[test]
fn synthetic_class_bindings_live_in_the_class_context() {
    use crate::scope::{BindingKind, BindingLocation, ScopeKind};
    let src = "var k; class C { #m() {} static #s() {} get #a() { return 1; } set #a(v) {} \
               [k] = 1; static [k + 1]; x = 2; #f; }";
    let sa = crate::with_front_end(src, Sloppy.opts(), crate::scope::analyze).unwrap();
    let class = sa
        .scopes()
        .iter()
        .find(|s| s.kind == ScopeKind::Class)
        .unwrap();
    let names: Vec<(&str, bool)> = class
        .bindings
        .iter()
        .map(|&b| {
            let binding = sa.binding(b);
            assert!(
                matches!(binding.kind, BindingKind::PrivateName { .. })
                    || binding.kind == BindingKind::ClassInner
            );
            let in_class_context = matches!(
                binding.location,
                BindingLocation::Context { scope, .. } if scope == class.id
            );
            (sa.name(binding.name), in_class_context)
        })
        .collect();
    assert_eq!(
        names,
        [
            ("C", false),
            ("#m", true),
            ("#s", true),
            ("#a", true),
            ("#f", true),
            ("#.brand", true),
            ("#.static-brand", true),
            ("#.set-a", true),
            ("#.class-field-0", true),
            ("#.class-field-1", true),
        ]
    );
    assert!(class.needs_context);
}

// ---- LDAR-ELIDE: dead binding `Ldar` (regopt rules O2, O9, O12; merged as arm 2, M11-P0) ----

use super::regopt::Mode as Arm;

/// The 15 stack-trace cases of the design (`t3.js`; the offsets of the expected texts below are
/// offsets in this text).
const LDAR_T3: &str = r#""use strict";
function show(tag, f) { try { f(); print(tag, "no throw"); } catch (e) { var s = String(e && e.stack).split("\n"); print(tag, "|", s[0], "|", s[1], "|", s[2]); } }
function c1() {
  this.a;
}
function c2() {
  return this.a.b;
}
function c3() {
  this.m(1);
}
function c4() {
  this.a = 1;
}
function c5() {
  var k = 1;
  this
    .a;
}
function c6() {
  try { this.a; } finally { k6 = 1; }
}
var k6;
function c7(p) {
  p.x;
}
function c8(p) {
  p.m();
}
class G { get g() { throw new Error("getter"); } c9() { this.g; } c10() { let v = this.g + 1; return v; } c11(p) { p; this.g; } }
function* c12() { this.a; yield 1; }
function c13(p) { if (p) { this.q.r = 2; } }
function c14(p) { for (var i = 0; i < 1; i++) this.a; }
function c15(p) { p.x = this; this.a; }
show("c1 this.a; (this undefined)", c1);
show("c2 return this.a.b", c2);
show("c3 this.m(1)", c3);
show("c4 this.a = 1", c4);
show("c5 this\\n.a", c5);
show("c6 try this.a", c6);
show("c7 p.x; (param)", c7);
show("c8 p.m(); (param)", c8);
show("c9 this.g getter", () => new G().c9());
show("c10 let v = this.g + 1", () => new G().c10());
show("c11 p; this.g;", () => new G().c11(1));
show("c12 generator this.a", () => c12().next());
show("c13 this.q.r = 2", () => c13.call({}, 1));
show("c14 loop this.a", c14);
show("c15 p.x = this; this.a", () => c15({}));
"#;

/// Route LDAR-A1-MOV-TEXT (reduced from lebab f3179): an owed `Ldar i` comes before a `Mov`
/// that the replay makes for an operand (the key of `u[e++] = i`), and the next instruction
/// (`SetKeyedProperty`) reads the accumulator. Rule O2 emits the owed load before that `Mov`.
/// The value of `u[e++] = i` is used (`n =`), so `i` is loaded again after it.
const LDAR_MOV: &str = "function mv(n, i) { var e = 0, u = []; n = i && (u[e++] = i); return u; }";

/// One unit per arm, from one scope analysis.
fn arm_units(src: &str, opts: SourceOpts, arms: &[Arm]) -> Vec<VerifiedUnit> {
    super::compile_modes(src, opts, arms)
        .unwrap_or_else(|e| panic!("{e}"))
        .0
}

/// The code lines and the position entries of the function named `name`, one per line, with
/// no byte column and no constant comment ("0 S> GetNamedProperty <this>, k0, s0", then
/// "| 0 S 201 (4:8)").
fn arm_listing(unit: &VerifiedUnit, name: &str) -> String {
    let text = ep9_bytecode::disassemble(unit.unit());
    let head = format!("name=\"{name}\" ");
    let body = text
        .split("\nfunction ")
        .find(|f| f.lines().next().is_some_and(|l| l.contains(&head)))
        .unwrap_or_else(|| panic!("no function {name}"));
    let mut out = Vec::new();
    let mut section = "";
    for line in body.lines().skip(1) {
        let t = line.trim();
        if !line.starts_with("    ") {
            section = t.split(' ').next().unwrap_or("");
            continue;
        }
        let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        match section {
            "code" => {
                let t = t.rsplit_once(" ; ").map_or(t, |(a, _)| a);
                let t = t.split_once("  ;").map_or(t, |(a, _)| a);
                out.push(words(t));
            }
            "positions" => out.push(format!("| {}", words(t))),
            _ => {}
        }
    }
    out.join("\n")
}

/// S1b: the expected texts of the design (section 3.2), positions too. Arm 2 gives the same
/// text for these functions (they have no other dead binding load), except that arm 2 (the
/// default) has rule O13 (STAR-DST): it fuses the `GetNamedProperty` + `Star r0` pair of c8.
#[test]
fn ldar_elide_expected_texts() {
    let strict = SourceOpts::script(Strictness::Strict);
    let units = arm_units(LDAR_T3, strict, &[Arm::Arm1, Arm::Arm2]);
    let cases: &[(&str, &str)] = &[
        (
            "c1",
            "0 S> GetNamedProperty <this>, k0, s0\n4 LdaUndefined\n5 Return\n| 0 S 201 (4:8)",
        ),
        (
            "c4",
            "0 S> LdaSmi [1]\n2 E> SetNamedProperty <this>, k0, s0\n6 LdaUndefined\n7 Return\n\
             | 0 S 292 (13:3)\n| 2 E 292 (13:3)",
        ),
        (
            "c5",
            "0 S> LdaSmi [1]\n2 Star r0\n4 S> GetNamedProperty <this>, k0, s0\n8 LdaUndefined\n\
             9 Return\n| 0 S 328 (16:7)\n| 4 S 347 (18:6)",
        ),
        (
            "c7",
            "0 S> GetNamedProperty a0, k0, s0\n4 LdaUndefined\n5 Return\n| 0 S 435 (25:3)",
        ),
        (
            "c8",
            "0 S> GetNamedProperty a0, k0, s0\n4 Star r0\n6 E> CallProperty0 r0, a0, s1\n\
             10 LdaUndefined\n11 Return\n| 0 S 463 (28:5)\n| 6 E 463 (28:5)",
        ),
        (
            "c11",
            "0 S> Ldar a0\n2 S> GetNamedProperty <this>, k0, s0\n6 LdaUndefined\n7 Return\n\
             | 0 S 585 (30:116)\n| 2 S 593 (30:124)",
        ),
        (
            "c15",
            "0 S> Ldar <this>\n2 E> SetNamedProperty a0, k0, s0\n\
             6 S> GetNamedProperty <this>, k1, s1\n10 LdaUndefined\n11 Return\n\
             | 0 S 756 (34:19)\n| 2 E 756 (34:19)\n| 6 S 773 (34:36)",
        ),
    ];
    // Arm 2, c8: the fused pair at offset 0; the offsets after it are 1 less.
    let c8_fused = "0 S> GetNamedPropertyStar a0, k0, s0, r0\n5 E> CallProperty0 r0, a0, s1\n\
                    9 LdaUndefined\n10 Return\n| 0 S 463 (28:5)\n| 5 E 463 (28:5)";
    let mut failures = Vec::new();
    for (arm, unit) in ["arm 1", "arm 2"].iter().zip(&units) {
        for &(name, want) in cases {
            let want = if (*arm, name) == ("arm 2", "c8") {
                c8_fused
            } else {
                want
            };
            let got = arm_listing(unit, name);
            if got != want {
                failures.push(format!("{arm} {name}:\n{got}\n-- want --\n{want}"));
            }
        }
        // c6: a throwing instruction inside a handler range keeps the load (O7).
        let c6 = arm_listing(unit, "c6");
        if !c6.contains("3 S> Ldar <this>\n5 E> GetNamedProperty <this>, k0, s0") {
            failures.push(format!("{arm} c6:\n{c6}"));
        }
    }
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    let extra = "function c16(p) { this.a = p; }\nfunction r1() { return this; }\n\
                 function x1() { var x; x = this; return x; }\nfunction q1(p, q) { p, this; q; }";
    let units = arm_units(extra, sloppy, &[Arm::Arm1, Arm::Arm2]);
    let cases: &[(&str, &str)] = &[
        (
            "c16",
            "0 S> Ldar a0\n2 E> SetNamedProperty <this>, k0, s0\n6 LdaUndefined\n7 Return\n\
             | 0 S 18 (1:19)\n| 2 E 18 (1:19)",
        ),
        (
            "r1",
            "0 S> Ldar <this>\n2 Return\n3 LdaUndefined\n4 Return\n| 0 S 48 (2:17)",
        ),
        (
            "x1",
            "0 S> Ldar <this>\n2 Star r0\n4 S> Ldar r0\n6 Return\n7 LdaUndefined\n8 Return\n\
             | 0 S 86 (3:24)\n| 4 S 96 (3:34)",
        ),
        (
            "q1",
            "0 S> Ldar a0\n2 S> LdaUndefined\n3 Return\n| 0 S 128 (4:21)\n| 2 S 137 (4:30)",
        ),
    ];
    for (arm, unit) in ["arm 1", "arm 2"].iter().zip(&units) {
        for &(name, want) in cases {
            let got = arm_listing(unit, name);
            if got != want {
                failures.push(format!("{arm} {name}:\n{got}\n-- want --\n{want}"));
            }
        }
    }
    // The Mov case (O2): arm 1 does not owe `Ldar a1` (no statement position) and emits it in
    // place; arm 2 owes it and emits it before `Mov r4, r3`. Arm 2 also drops the dead binding
    // load `Ldar r1` (the object, class B-N).
    let units = arm_units(LDAR_MOV, sloppy, &[Arm::Arm1, Arm::Arm2]);
    let head =
        "0 S> LdaZero\n1 Star r0\n3 S> CreateEmptyArrayLiteral s0\n5 Star r1\n7 S> Ldar a1\n";
    let want1 = format!(
        "{head}9 JumpIfToBooleanFalse @34\n11 Ldar r1\n13 Ldar r0\n15 E> ToNumeric s1\n\
         17 Star r4\n19 E> Inc s1\n21 Star r0\n23 Ldar a1\n25 Mov r4, r3\n\
         28 E> SetKeyedProperty r1, r3, s2\n32 Ldar a1\n34 Star a0\n36 S> Ldar r1\n38 Return\n\
         39 LdaUndefined\n40 Return\n| 0 S 24 (1:25)\n| 3 S 31 (1:32)\n| 7 S 39 (1:40)\n\
         | 15 E 51 (1:52)\n| 19 E 51 (1:52)\n| 28 E 49 (1:50)\n| 36 S 62 (1:63)"
    );
    let want2 = format!(
        "{head}9 JumpIfToBooleanFalse @32\n11 Ldar r0\n13 E> ToNumeric s1\n15 Star r4\n\
         17 E> Inc s1\n19 Star r0\n21 Ldar a1\n23 Mov r4, r3\n\
         26 E> SetKeyedProperty r1, r3, s2\n30 Ldar a1\n32 Star a0\n34 S> Ldar r1\n36 Return\n\
         37 LdaUndefined\n38 Return\n| 0 S 24 (1:25)\n| 3 S 31 (1:32)\n| 7 S 39 (1:40)\n\
         | 13 E 51 (1:52)\n| 17 E 51 (1:52)\n| 26 E 49 (1:50)\n| 34 S 62 (1:63)"
    );
    for ((arm, unit), want) in ["arm 1", "arm 2"].iter().zip(&units).zip([want1, want2]) {
        let got = arm_listing(unit, "mv");
        if got != want {
            failures.push(format!("{arm} mv:\n{got}\n-- want --\n{want}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// The default is arm 2 (M11-P0, DL M11-P0-LDAR-VERDICT): every golden case gives the same
/// bytes through [`compile_case`] and in arm 2. Arm 0 is the test-only reference of T1: the
/// m10-p5 bytecode (the octane-typescript dump sha256 288c4ded...).
#[test]
fn ldar_elide_default_is_arm2() {
    for &(name, mode, src) in CASES {
        let a2 = arm_units(src, mode.opts(), &[Arm::Arm2]);
        let default = compile_case(mode, src).unwrap();
        assert_eq!(a2[0].to_bytes(), default.to_bytes(), "{name}");
    }
}

/// One decoded instruction for T1.
struct T1Insn {
    off: u32,
    op: Opcode,
    /// The opcode and every operand other than a jump operand.
    text: String,
    target: Option<u32>,
    /// The targets of a jump table (a `SWITCH` opcode), in table order.
    table: Vec<u32>,
    ldar: Option<ep9_bytecode::Register>,
}

fn t1_decode(f: &ep9_bytecode::Function) -> Vec<T1Insn> {
    use ep9_bytecode::{Constant, OperandKind as K};
    let mut out = Vec::new();
    for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
        let insn = insn.expect("verified code decodes");
        let mut text = format!("{:?}", insn.opcode);
        let mut table = Vec::new();
        for k in 0..insn.operand_count() {
            if !matches!(insn.operand_kind(k), K::JumpFwd | K::JumpBack) {
                write!(text, " {}", insn.operand(k)).unwrap();
            }
            if insn.opcode.info().flags.contains(OpcodeFlags::SWITCH)
                && insn.operand_kind(k) == K::Const
                && let Some(Constant::JumpTable(t)) = f.constants.get(insn.operand(k) as usize)
            {
                table.extend(t.iter().map(|e| insn.offset + e));
            }
        }
        out.push(T1Insn {
            off: insn.offset,
            op: insn.opcode,
            text,
            target: insn.jump_target(),
            table,
            ldar: (insn.opcode == Opcode::Ldar).then(|| insn.register(0)),
        });
    }
    out
}

/// Offsets that a jump, a jump table, a handler target or a handler-range edge names.
fn t1_labels(f: &ep9_bytecode::Function, code: &[T1Insn]) -> std::collections::BTreeSet<u32> {
    use ep9_bytecode::{Constant, OperandKind as K};
    let mut out: std::collections::BTreeSet<u32> = code.iter().filter_map(|i| i.target).collect();
    for h in &f.handlers {
        out.extend([h.start, h.end, h.target]);
    }
    for insn in ep9_bytecode::Instructions::new(&f.bytecode) {
        let insn = insn.expect("verified code decodes");
        if !insn.opcode.info().flags.contains(OpcodeFlags::SWITCH) {
            continue;
        }
        for k in 0..insn.operand_count() {
            if insn.operand_kind(k) == K::Const
                && let Some(Constant::JumpTable(t)) = f.constants.get(insn.operand(k) as usize)
            {
                out.extend(t.iter().map(|e| insn.offset + e));
            }
        }
    }
    out
}

/// For each instruction of `code` (the decoded `f`), the source offset that covers it
/// (`BC/positions.rs` `position_at`: the last entry at or before it; the last entry of the
/// longest prefix of `f.positions` whose entries are at or before the offset). One forward
/// pass: the offsets of `code` grow, so each prefix holds the one before it.
fn t1_covering(f: &ep9_bytecode::Function, code: &[T1Insn]) -> Vec<Option<u32>> {
    let mut n = 0;
    code.iter()
        .map(|x| {
            while f
                .positions
                .get(n)
                .is_some_and(|p| p.bytecode_offset <= x.off)
            {
                n += 1;
            }
            n.checked_sub(1).map(|k| f.positions[k].source_offset)
        })
        .collect()
}

/// The code offsets of the position entries of a function, built once per function.
struct T1Entries {
    /// Of the statement entries.
    stmt: std::collections::HashSet<u32>,
    /// Of the expression entries.
    expr: std::collections::HashSet<u32>,
    /// Of all entries.
    all: std::collections::HashSet<u32>,
}

fn t1_entries(f: &ep9_bytecode::Function) -> T1Entries {
    let of = |stmt: Option<bool>| {
        f.positions
            .iter()
            .filter(|p| stmt.is_none_or(|s| p.is_statement == s))
            .map(|p| p.bytecode_offset)
            .collect()
    };
    T1Entries {
        stmt: of(Some(true)),
        expr: of(Some(false)),
        all: of(None),
    }
}

/// Why the load at `code[k]` is not dead (rule L1, with L2: `Mov` instructions may come first),
/// or `Ok(n)`: `code[n]` writes the accumulator and does not read it. With `o7` (a load that
/// the arm kept), a throwing `code[n]` inside a handler range is a reason too (rule O2 emits the
/// owed load there; the load is still dead: a handler gets the exception in the accumulator),
/// and so is a `Mov` run before the write (rule O2 emits the owed load before an emitted `Mov`). A label or a
/// statement entry is a reason on every instruction of the scan with `o7`, and only on
/// `code[k + 1]` without it. `entries`: [`t1_entries`] of `f`.
fn t1_dead_after(
    f: &ep9_bytecode::Function,
    code: &[T1Insn],
    k: usize,
    labels: &std::collections::BTreeSet<u32>,
    entries: &T1Entries,
    o7: bool,
) -> Result<usize, &'static str> {
    let stmt_at = |off: u32| entries.stmt.contains(&off);
    let mut n = k + 1;
    loop {
        let Some(x) = code.get(n) else {
            return Err("function end");
        };
        let info = x.op.info();
        let write_only = info.acc.writes()
            && !info.acc.reads()
            && !info.flags.contains(OpcodeFlags::JUMP)
            && !info.flags.contains(OpcodeFlags::SWITCH)
            && !info.flags.contains(OpcodeFlags::GENERATOR)
            && x.op != Opcode::Debugger;
        if x.op != Opcode::Mov && !write_only {
            return Err("live");
        }
        // A label or a statement entry on the next instruction settles an owed load (O2, O9).
        // After a `Mov` run (L2) a deferred transfer replaced the load, so without `o7` the
        // test is liveness only: the load is dead even when the write is at a label or a
        // statement entry.
        let first = n == k + 1 || o7;
        if first && labels.contains(&x.off) {
            return Err("label");
        }
        if first && stmt_at(x.off) {
            return Err("statement");
        }
        if x.op == Opcode::Mov {
            n += 1;
            continue;
        }
        let in_range = f.handlers.iter().any(|h| h.start <= x.off && x.off < h.end);
        if o7 && info.flags.contains(OpcodeFlags::THROWS) && in_range {
            return Err("handler range");
        }
        if o7 && n > k + 1 {
            // L2: dead, but O2 emits the owed load before the emitted `Mov`.
            return Err("mov");
        }
        return Ok(n);
    }
}

/// O9, O6: `code[n]` is an `Ldar` from a register that the arm does not owe (`deferred`), with
/// no position entry, and the next instruction is a flush (a jump, a switch, `Debugger`, a
/// generator instruction, or a label). `entries`: [`t1_entries`] of the function.
fn t1_anchor(
    code: &[T1Insn],
    n: usize,
    labels: &std::collections::BTreeSet<u32>,
    entries: &T1Entries,
    deferred: impl Fn(ep9_bytecode::Register) -> bool,
) -> bool {
    let Some(x) = code.get(n) else { return false };
    let Some(next) = code.get(n + 1) else {
        return false;
    };
    let flags = next.op.info().flags;
    x.ldar.is_some_and(deferred)
        && !entries.all.contains(&x.off)
        && (labels.contains(&next.off)
            || next.op == Opcode::Debugger
            || flags.contains(OpcodeFlags::JUMP)
            || flags.contains(OpcodeFlags::SWITCH)
            || flags.contains(OpcodeFlags::GENERATOR))
}

/// The result of [`ldar_elision_differences`].
#[derive(Default)]
pub(crate) struct T1Report {
    /// Broken invariants (INV-1, INV-2, INV-4); empty when the arm is correct.
    pub(crate) differences: Vec<String>,
    /// Dead statement-position loads that the arm keeps, with the reason ("handler range",
    /// "statement", "label", "mov").
    pub(crate) kept: Vec<String>,
    /// Per function: the binding loads that the arm dropped ("load a0"), for guard v2.
    pub(crate) dropped: Vec<Vec<String>>,
    /// T9: each `S> Ldar` of the arm as "<arm-0 mark of the same instruction> | <next>": the
    /// mark is "S>" or "-" (the load took a carried statement); next is "dead" (L1) or the
    /// reason of [`t1_dead_after`].
    pub(crate) statement_loads: Vec<String>,
}

/// T1, the stream differential: `src` in arm 0 and in `arm`. The only missing instructions are
/// `Ldar` from the receiver, a parameter or a named local whose value no instruction reads
/// (L1, L2; arm 1: only a load with a statement entry). Every other instruction, operand, jump
/// target, constant, slot and handler range is the same (INV-4). Each kept instruction has the
/// same covering source offset (INV-1). The statement entries are the same in count and order;
/// the entry of a dropped load is on the next instruction, with that instruction's own arm-0
/// offset if it had an entry, else the statement offset (INV-2).
pub(crate) fn ldar_elision_differences(src: &str, opts: SourceOpts, arm: Arm) -> T1Report {
    let mut rep = T1Report::default();
    // The arm-1 rules: a T3 mutant is arm 1 with one rule broken, except mutant 10: it is arm 2
    // with one rule broken, so the arm-2 rules judge it.
    let arm2 = matches!(arm, Arm::Arm2 | Arm::Mutant(10));
    let arm1 = matches!(arm, Arm::Arm1 | Arm::Mutant(_)) && !arm2;
    let (units, named) = match super::compile_modes(src, opts, &[Arm::Arm0, arm]) {
        Ok(t) => t,
        Err(e) => {
            rep.differences.push(format!("compile: {e}"));
            return rep;
        }
    };
    // STAR-DST (rule O13): the arm through the expansion (a fused instruction equals its pair;
    // the arm-2 default fuses the set; the expansion gives each pair back).
    let [u0, un] = [0, 1].map(|i| star_dst_expand_unit(units[i].unit()));
    let (u0, un) = (&u0, &un);
    if u0.functions.len() != un.functions.len() {
        rep.differences.push("function counts differ".into());
        return rep;
    }
    for (fi, (f0, fnn)) in u0.functions.iter().zip(&un.functions).enumerate() {
        let n_named = named[fi];
        let load = |r: ep9_bytecode::Register| {
            r == ep9_bytecode::Register::RECEIVER
                || r.parameter_index().is_some()
                || r.local_index().is_some_and(|i| i < n_named)
        };
        let mut dropped = Vec::new();
        let mut diff = |d: String| rep.differences.push(format!("f{fi}: {d}"));
        let (a0, an) = (t1_decode(f0), t1_decode(fnn));
        let labels0 = t1_labels(f0, &a0);
        let (e0, en) = (t1_entries(f0), t1_entries(fnn));
        let stmt0 = |off: u32| e0.stmt.contains(&off);
        // Arm 2 emits a binding `Ldar` that has an expression entry in place (O2 does not owe
        // it), so T1 does not align it as a dropped load.
        let expr0 = |off: u32| arm2 && e0.expr.contains(&off);
        // Alignment: map[i] = the index in `an` of `a0[i]`, None for a dropped load.
        let mut map: Vec<Option<usize>> = Vec::with_capacity(a0.len());
        let mut j = 0;
        let mut broken = false;
        // A run of `Ldar` in arm 0 maps to the run of `Ldar` at `j` in the arm: the arm keeps a
        // subsequence of the run (it drops a load that the next `Ldar` replaces; it keeps the
        // O9 anchor and a load that a flush materializes: `p, this; debugger;` keeps both). Of
        // the alignments, T1 takes one with the fewest drops that break a rule below, and then
        // the one that keeps the earliest loads (an expression-position load stays in place).
        let mut run: Vec<Option<usize>> = Vec::new();
        let mut run_start = 0;
        for (i, x) in a0.iter().enumerate() {
            if x.op == Opcode::Ldar && (i == 0 || a0[i - 1].op != Opcode::Ldar) {
                let e = a0[i..].iter().take_while(|z| z.op == Opcode::Ldar).count();
                let f = an
                    .get(j..)
                    .map_or(0, |r| r.iter().take_while(|z| z.op == Opcode::Ldar).count());
                // `bad[ii]`: dropping `a0[i + ii]` is a difference (the rules of the drop below).
                let bad: Vec<usize> = (i..i + e)
                    .map(|ii| {
                        let ok = a0[ii].ldar.is_some_and(load)
                            && (!arm1 || stmt0(a0[ii].off))
                            && t1_dead_after(f0, &a0, ii, &labels0, &e0, false).is_ok();
                        usize::from(!ok)
                    })
                    .collect();
                // cost[ii][kk]: the fewest bad drops that align arm loads kk.. with arm-0 loads
                // ii.. of the run (usize::MAX: none).
                let mut cost = vec![vec![usize::MAX; f + 1]; e + 1];
                cost[e][f] = 0;
                for ii in (0..e).rev() {
                    for kk in (0..=f).rev() {
                        let drop = cost[ii + 1][kk].saturating_add(bad[ii]);
                        let keep = if kk < f && an[j + kk].text == a0[i + ii].text {
                            cost[ii + 1][kk + 1]
                        } else {
                            usize::MAX
                        };
                        cost[ii][kk] = drop.min(keep);
                    }
                }
                run = vec![None; e];
                run_start = i;
                if cost[0][0] != usize::MAX {
                    let mut kk = 0;
                    for ii in 0..e {
                        if kk < f
                            && an[j + kk].text == a0[i + ii].text
                            && cost[ii + 1][kk + 1] == cost[ii][kk]
                        {
                            run[ii] = Some(j + kk);
                            kk += 1;
                        }
                    }
                }
            }
            let in_run = x.op == Opcode::Ldar;
            let matched = if in_run {
                run[i - run_start] == Some(j)
            } else {
                an.get(j).is_some_and(|y| y.text == x.text)
            };
            if matched {
                map.push(Some(j));
                j += 1;
                continue;
            }
            if in_run && run[i - run_start].is_some() {
                // The arm has a load here that arm 0 does not have.
                diff(format!(
                    "instructions differ at @{} ({}) and @{} ({})",
                    x.off,
                    x.text,
                    an.get(j).map_or(u32::MAX, |y| y.off),
                    an.get(j).map_or("end", |y| y.text.as_str())
                ));
                broken = true;
                break;
            }
            match x.ldar {
                Some(r) if load(r) => {
                    if arm1 && !stmt0(x.off) {
                        diff(format!(
                            "@{} Ldar {r} with no statement entry is gone",
                            x.off
                        ));
                    }
                    if let Err(why) = t1_dead_after(f0, &a0, i, &labels0, &e0, false) {
                        diff(format!(
                            "@{} Ldar {r} is gone and is not dead ({why})",
                            x.off
                        ));
                    }
                    if r != ep9_bytecode::Register::RECEIVER {
                        dropped.push(format!("load {r}"));
                    }
                    map.push(None);
                }
                _ => {
                    diff(format!(
                        "instructions differ at @{} ({}) and @{} ({})",
                        x.off,
                        x.text,
                        an.get(j).map_or(u32::MAX, |y| y.off),
                        an.get(j).map_or("end", |y| y.text.as_str())
                    ));
                    broken = true;
                    break;
                }
            }
        }
        if !broken && j != an.len() {
            diff(format!("{} more instructions", an.len() - j));
            broken = true;
        }
        rep.dropped.push(dropped);
        if broken {
            continue;
        }
        let len0 = f0.bytecode.len() as u32;
        let lenn = fnn.bytecode.len() as u32;
        let index0: std::collections::HashMap<u32, usize> =
            a0.iter().enumerate().map(|(i, x)| (x.off, i)).collect();
        // The offset in `an` of the instruction at (or, for a dropped load, after) `off`.
        let map_off = |off: u32| -> u32 {
            if off >= len0 {
                return lenn;
            }
            let i = index0[&off];
            map[i..].iter().find_map(|m| *m).map_or(lenn, |j| an[j].off)
        };
        let (cov0, covn) = (t1_covering(f0, &a0), t1_covering(fnn, &an));
        for (i, x) in a0.iter().enumerate() {
            let Some(j) = map[i] else { continue };
            let y = &an[j];
            if let Some(t) = x.target
                && y.target != Some(map_off(t))
            {
                diff(format!("@{}: jump target differs", x.off));
            }
            if !x
                .table
                .iter()
                .map(|&t| map_off(t))
                .eq(y.table.iter().copied())
            {
                diff(format!("@{}: jump table differs", x.off));
            }
            // INV-1.
            if cov0[i] != covn[j] {
                diff(format!(
                    "@{} {}: source offset {:?} -> {:?} (INV-1)",
                    x.off, x.text, cov0[i], covn[j]
                ));
            }
        }
        // INV-2.
        let s0: Vec<_> = f0.positions.iter().filter(|p| p.is_statement).collect();
        let sn: Vec<_> = fnn.positions.iter().filter(|p| p.is_statement).collect();
        if s0.len() != sn.len() {
            diff(format!(
                "statement entries {} -> {} (INV-2)",
                s0.len(),
                sn.len()
            ));
        } else {
            for (p, q) in s0.iter().zip(&sn) {
                let at = map_off(p.bytecode_offset);
                let src = if map[index0[&p.bytecode_offset]].is_some() {
                    p.source_offset
                } else {
                    // The entry moved to the next instruction: its own arm-0 offset, if any.
                    let next = a0
                        .iter()
                        .enumerate()
                        .skip(index0[&p.bytecode_offset] + 1)
                        .find(|(i, _)| map[*i].is_some())
                        .map(|(_, x)| x.off);
                    next.and_then(|o| f0.positions.iter().find(|e| e.bytecode_offset == o))
                        .map_or(p.source_offset, |e| e.source_offset)
                };
                if q.bytecode_offset != at || q.source_offset != src {
                    diff(format!(
                        "statement @{} {} -> @{} {} (want @{at} {src}; INV-2)",
                        p.bytecode_offset, p.source_offset, q.bytecode_offset, q.source_offset
                    ));
                }
            }
        }
        // INV-4: the side tables.
        if f0.register_count != fnn.register_count
            || !same_constants(&f0.constants, &fnn.constants)
            || f0.feedback_slots != fnn.feedback_slots
            || f0.handlers.len() != fnn.handlers.len()
        {
            diff("frame size or side tables differ".into());
        }
        for (h, g) in f0.handlers.iter().zip(&fnn.handlers) {
            if (map_off(h.start), map_off(h.end), map_off(h.target)) != (g.start, g.end, g.target)
                || h.context != g.context
                || h.kind != g.kind
            {
                diff(format!("handler [{}, {}) differs", h.start, h.end));
            }
        }
        // The dead statement-position loads that the arm keeps (a load that has the statement
        // entry in arm 0 too; arm 1 moves the entry of a dropped load to a later `Ldar`).
        if arm != Arm::Arm0 {
            let labels = t1_labels(fnn, &an);
            let mut back = vec![None; an.len()];
            for (i, m) in map.iter().enumerate() {
                if let Some(j) = m {
                    back[*j] = Some(i);
                }
            }
            for (k, y) in an.iter().enumerate() {
                if y.ldar.is_some_and(load) && en.stmt.contains(&y.off) {
                    let mark = if back[k].is_some_and(|i| stmt0(a0[i].off)) {
                        "S>"
                    } else {
                        "-"
                    };
                    let next = t1_dead_after(fnn, &an, k, &labels, &en, true)
                        .map_or_else(|e| e, |_| "dead");
                    let in_range = fnn
                        .handlers
                        .iter()
                        .any(|h| h.start <= y.off && y.off < h.end);
                    rep.statement_loads.push(format!(
                        "{mark} | {next} | {}",
                        if in_range { "inTry" } else { "noTry" }
                    ));
                }
                let stmt = back[k].is_some_and(|i| stmt0(a0[i].off));
                match y.ldar {
                    Some(r) if load(r) && stmt => {
                        match t1_dead_after(fnn, &an, k, &labels, &en, true) {
                            // O9: the anchor of a statement whose owed load a deferred transfer
                            // replaced; the flush after it materializes that transfer (`p, this;
                            // debugger;`, as in arm 0).
                            Ok(n)
                                if t1_anchor(&an, n, &labels, &en, |s| {
                                    s == ep9_bytecode::Register::RECEIVER || !load(s)
                                }) =>
                            {
                                rep.kept.push(format!("f{fi} @{} Ldar {r}: anchor", y.off));
                            }
                            Ok(_) => diff(format!("@{} S> Ldar {r} is dead and is kept", y.off)),
                            Err(why @ ("handler range" | "statement" | "label" | "mov")) => {
                                rep.kept.push(format!("f{fi} @{} Ldar {r}: {why}", y.off));
                            }
                            Err(_) => {}
                        }
                    }
                    // Arm 2 does not owe a binding `Ldar` that has an expression entry: it is
                    // emitted in place, as in arm 0, so that the next instruction keeps its
                    // source offset (INV-1).
                    Some(r)
                        if load(r)
                            && back[k].is_some_and(|i| expr0(a0[i].off))
                            && t1_dead_after(fnn, &an, k, &labels, &en, true) == Ok(k + 1) =>
                    {
                        rep.kept.push(format!("f{fi} @{} Ldar {r}: expr", y.off));
                    }
                    // Arm 2 owes each other `Ldar` from a binding register (O2), also with no
                    // statement entry, and drops it when the next instruction writes the
                    // accumulator (L1). After a `Mov` (L2) it can stay: O2 emits an owed load
                    // before an emitted `Mov`, and T1 cannot tell that `Mov` from one that the
                    // replay makes for an operand of the next instruction.
                    Some(r)
                        if arm2
                            && r != ep9_bytecode::Register::RECEIVER
                            && load(r)
                            && t1_dead_after(fnn, &an, k, &labels, &en, true) == Ok(k + 1) =>
                    {
                        diff(format!("@{} Ldar {r} is dead and is kept", y.off));
                    }
                    _ => {}
                }
            }
        }
    }
    rep
}

/// T1 on the golden cases and the design cases, in arm 1 and arm 2: no difference, and each
/// kept dead load has a reason.
#[test]
fn ldar_elision_differential() {
    let mut failures = Vec::new();
    let mut kept = 0;
    let extra: &[(&str, Mode, &str)] = &[
        ("t3", Strict, LDAR_T3),
        (
            "extra",
            Sloppy,
            "function c16(p) { this.a = p; } function r1() { return this; } \
             function x1() { var x; x = this; return x; } function q1(p, q) { p, this; q; } \
             function t1(p) { try { p; } catch (e) {} } function t2(p) { try { p; } finally {} } \
             function t3(p, q) { p; try { q.x; } catch (e) { this.a; } }",
        ),
        // A deferred transfer replaces the owed load, then a `Mov`; the next write is at a
        // statement entry (w1) or at a handler-range end (w8). The dropped load is dead.
        (
            "replaced",
            Sloppy,
            "function w1(p) { var r; r = (p, this); return r; } \
             function w8(p) { var r; try { r = (p, this); } catch (e) {} return r; }",
        ),
        // O12, the throw default. u24: a load before a throw at the next statement is kept.
        // u25: the `LdaGlobal` of a declared global has no expression position of its own; it
        // takes the carried statement with the throw default, the offset of `g25` (INV-1).
        (
            "throw default",
            Sloppy,
            "function u24(p) { p; undefined_global_zz; } \
             var g25; function u25() { return this === g25; }",
        ),
        // A dead load with no statement entry: arm 1 keeps it, arm 2 drops it.
        ("unmarked", Sloppy, "function f(p) { return (0, p, 1); }"),
        // A dead statement load before an emitted `Mov` (L2): O2 emits the owed load before
        // the `Mov`, so it is kept with the reason "mov" (corpus: babel, chai, lebab).
        (
            "mov",
            Sloppy,
            "function v7() { this.a({ b: G.c.d }); this.f.g(this.h.i.j); }",
        ),
        // Arm 2: an owed binding load with an expression position (the spread) that a throw
        // inside a handler range emits keeps its position (INV-1; corpus: Temporal tests).
        (
            "expression",
            Sloppy,
            "function e1(x) { try { f({ ...x }); } catch (e) {} }",
        ),
        // Arm 2: a dead binding load with an expression position, followed by an instruction
        // that has no entry of its own (`LdaSmi`, `Star`). The load stays, or the next
        // instruction gets an earlier source offset (INV-1; Codex r2).
        (
            "expression dead",
            Sloppy,
            "function e2(x) { return (0, { ...(x, 1) }) } function e3(x) { this, { ...(x, 1) }; } function e4(x, y) { return (0, { ...(x, y) }) }",
        ),
        // O2: an owed load before a `Mov` that the replay makes for an operand (lebab f3179).
        ("mov operand", Sloppy, LDAR_MOV),
        // O9, O6: the anchor `S> Ldar a0`, then a deferred `Ldar <this>` that a flush (a label,
        // a jump, `Debugger`) materializes. Every arm keeps both loads (the same bytecode as
        // arm 0; Codex r3).
        (
            "anchor",
            Sloppy,
            "function a1(p) { p, this; debugger; } function a2(p, q) { p, q, this; debugger; } \
             function a3(p) { (p, this); debugger; } function a4(p) { p, this; while (g) {} } \
             function a5(p) { p, this; do {} while (g); } function a6(p) { p, this; for (;;) {} } \
             function a7(p) { p, this; x: { break x; } } function a8(p) { this, p, this; debugger; } \
             function a9(p) { try { p, this; debugger; } catch (e) {} }",
        ),
    ];
    for &(name, mode, src) in CASES.iter().chain(extra) {
        for arm in [Arm::Arm1, Arm::Arm2] {
            let r = ldar_elision_differences(src, mode.opts(), arm);
            for d in r.differences {
                failures.push(format!("{name} {arm:?}: {d}"));
            }
            kept += r.kept.len();
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(kept > 0, "the cases have a kept load (c6, c11)");
}

/// T3, the negative tests: each replay mutant breaks one rule, and T1 (or the expected text)
/// finds it.
#[test]
fn ldar_elision_mutants_fail() {
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    let strict = SourceOpts::script(Strictness::Strict);
    let t1_fails = |m: u8, src: &str, opts: SourceOpts, needle: &str| {
        let d = ldar_elision_differences(src, opts, Arm::Mutant(m)).differences;
        assert!(d.iter().any(|d| d.contains(needle)), "mutant {m}: {d:?}");
        true
    };
    // (a) the owed load is never emitted: `x = p` becomes `Mov a0, r0` (a live load is gone).
    assert!(t1_fails(
        1,
        "function f(p) { var x; x = p; return x; } function g() { return this; }",
        sloppy,
        "instructions differ"
    ));
    // (b) policy P1 (the statement offset wins): `this.a;` reports 4:3 (INV-1).
    assert!(t1_fails(2, LDAR_T3, strict, "INV-1"));
    // (c) two statements share one entry: `p; this.a;` (INV-2).
    assert!(t1_fails(3, "function f(p) { p; this.a; }", sloppy, "INV-2"));
    // (d) the carry forces the next temporary `Star`: the expected texts fail.
    let u = arm_units(LDAR_T3, strict, &[Arm::Mutant(4)]);
    assert_ne!(
        arm_listing(&u[0], "c1"),
        "0 S> GetNamedProperty <this>, k0, s0\n4 LdaUndefined\n5 Return\n| 0 S 201 (4:8)"
    );
    assert_ne!(
        arm_listing(&u[0], "c8"),
        "0 S> GetNamedProperty a0, k0, s0\n4 Star r0\n6 E> CallProperty0 r0, a0, s1\n\
         10 LdaUndefined\n11 Return\n| 0 S 463 (28:5)\n| 6 E 463 (28:5)"
    );
    // (e) the elided path clears the carry: the entry of `this.a;` is lost (INV-2).
    assert!(t1_fails(5, "function f() { this.a; }", sloppy, "INV-2"));
    // (f) no anchor: `p, this; q;` loses the entry of `p, this;` (INV-2).
    assert!(t1_fails(
        6,
        "function f(p, q) { p, this; q; }",
        sloppy,
        "INV-2"
    ));
    // (g) the throw default of O12 is not used: a throwing instruction with no expression
    // position of its own takes the carried statement offset; the `LdaGlobal` of `g25` reports
    // the offset of `return` (INV-1).
    assert!(t1_fails(
        7,
        "var g25; function u25() { return this === g25; }",
        sloppy,
        "INV-1"
    ));
    // (h) a jump table names its targets in the wrong order: `SwitchOnSmi` and
    // `SwitchOnGeneratorState` resume at the wrong path.
    assert!(t1_fails(
        8,
        "function* g(a) { var x = yield a; return x; }",
        sloppy,
        "jump table differs"
    ));
    // (i) arm 1 drops a dead load with no statement entry (an arm-2 rule).
    assert!(t1_fails(
        9,
        "function f(p) { return (0, p, 1); }",
        sloppy,
        "with no statement entry is gone"
    ));
    // (j) arm 2 without the emit of an owed load before a `Mov` that the replay makes: `Ldar
    // a1` comes after `Mov r4, r3`, so T1 sees a live load that is gone and a changed order
    // (corpus: lebab f3179, babylonjs). The arm-2 rules judge mutant 10.
    assert!(t1_fails(10, LDAR_MOV, sloppy, "is gone and is not dead"));
    // The correct arm passes on the same sources.
    for arm in [Arm::Arm1, Arm::Arm2] {
        let r = ldar_elision_differences(LDAR_MOV, sloppy, arm);
        assert!(r.differences.is_empty(), "{arm:?}: {:?}", r.differences);
    }
    for src in [
        "function f(p) { return (0, p, 1); }",
        "function* g(a) { var x = yield a; return x; }",
        "function f(p) { var x; x = p; return x; } function g() { return this; }",
        "function f(p) { p; this.a; }",
        "function f() { this.a; }",
        "function f(p, q) { p, this; q; }",
        "var g25; function u25() { return this === g25; }",
    ] {
        let r = ldar_elision_differences(src, sloppy, Arm::Arm1);
        assert!(r.differences.is_empty(), "{src}: {:?}", r.differences);
    }
}

/// T1 on the script files named in `EP9_LDAR_T1_FILES` (`:`-separated, sloppy scripts), in arm 1
/// and arm 2; prints the kept loads by reason. On demand:
///
/// ```text
/// EP9_LDAR_T1_FILES=a.js:b.js cargo test -p ep9_frontend --release --lib ldar_elision_on_files -- --ignored --nocapture
/// ```
#[test]
#[ignore = "on demand: needs EP9_LDAR_T1_FILES"]
fn ldar_elision_on_files() {
    let files = std::env::var("EP9_LDAR_T1_FILES").unwrap_or_default();
    let mut failures = Vec::new();
    for path in files.split(':').filter(|p| !p.is_empty()) {
        let src = std::fs::read_to_string(path).expect("read the file");
        for arm in [Arm::Arm1, Arm::Arm2] {
            let r = ldar_elision_differences(&src, SourceOpts::script(Strictness::Sloppy), arm);
            let mut why: std::collections::BTreeMap<String, usize> = Default::default();
            for k in &r.kept {
                *why.entry(k.rsplit(": ").next().unwrap_or("").to_owned())
                    .or_default() += 1;
            }
            let dropped: usize = r.dropped.iter().map(Vec::len).sum();
            println!(
                "{path} {arm:?}: {} differences, {dropped} binding loads dropped, kept {why:?}",
                r.differences.len()
            );
            for k in &r.kept {
                println!("  kept {k}");
            }
            let mut t9: std::collections::BTreeMap<&str, usize> = Default::default();
            for k in &r.statement_loads {
                *t9.entry(k.as_str()).or_default() += 1;
            }
            for (k, n) in t9 {
                println!("  T9 S> Ldar {n:>6}  {k}");
            }
            failures.extend(
                r.differences
                    .into_iter()
                    .map(|d| format!("{path} {arm:?}: {d}")),
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// T5, the statement-table cases (the stand-in for a debugger step; no debugger exists yet):
/// each case keeps its statement entries in count and order in every arm (T1), and the literal
/// offsets pin both statement-offset forms (the statement start, and the own offset of the
/// instruction that took the entry).
#[test]
fn ldar_elision_statement_cases() {
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    let src = "function s1(p, q) { p; this; q; }\n\
               function s2(p, q) { p, this; q; }\n\
               function s3(x) { this; while (x) { x = 0; } }\n\
               function s4() { this; try { s4(); } catch (e) {} }\n\
               function s5() { this; }\n\
               class B {} class D extends B { constructor(c) { if (c) super(); this; } }\n\
               function s7() { return () => { this.a; }; }\n\
               function s8(p) { switch (p) { case 1: p = 2; break; case 2: return p; } }\n";
    for arm in [Arm::Arm1, Arm::Arm2] {
        let r = ldar_elision_differences(src, sloppy, arm);
        assert!(r.differences.is_empty(), "{arm:?}: {:?}", r.differences);
    }
    let units = arm_units(src, sloppy, &[Arm::Plain, Arm::Arm0, Arm::Arm1, Arm::Arm2]);
    let statements = |u: &VerifiedUnit| -> Vec<Vec<u32>> {
        u.unit().functions.iter().map(statement_positions).collect()
    };
    for u in &units[1..] {
        assert_eq!(
            statements(u),
            statements(&units[0]),
            "statement offsets in a mode"
        );
    }
    let has = |u: &VerifiedUnit, name: &str, needle: &str| arm_listing(u, name).contains(needle);
    for (arm, u) in ["arm 1", "arm 2"].iter().zip(&units[2..]) {
        // `p; this; q;`: 3 entries; the last one moves to the implicit return.
        assert!(
            has(u, "s1", "0 S> Ldar a0\n2 S> Ldar <this>\n4 S> LdaUndefined"),
            "{arm}"
        );
        // `p, this; q;`: the anchor keeps the entry of `p, this;`.
        assert!(has(u, "s2", "0 S> Ldar a0\n2 S> LdaUndefined"), "{arm}");
        // Before a loop label, before a `try`: the load stays.
        assert!(has(u, "s3", "0 S> Ldar <this>\n2 S> Ldar a0"), "{arm}");
        assert!(
            has(u, "s4", "0 S> Ldar <this>\n2 S> LdaCurrentContext"),
            "{arm}"
        );
        // The last statement: the entry is on the implicit return.
        assert!(
            has(u, "s5", "0 S> LdaUndefined\n1 Return\n| 0 S 181 (5:17)"),
            "{arm}"
        );
        // A derived constructor reads `this` with a hole check if `super()` may not have run (the
        // load is live); an arrow reads it from a context slot (no `Ldar`).
        assert_eq!(arm_listing(u, "D"), arm_listing(&units[1], "D"), "{arm}");
        assert!(has(
            u,
            "s8",
            "0 S> LdaSmi [1]\n2 TestEqualStrict a0, s0\n5 Mov a0, r0"
        ));
    }
    // The arrow function (no name): the same text in every arm.
    let text = |u: &VerifiedUnit| ep9_bytecode::disassemble(u.unit());
    let arrow = |t: String| {
        t.split("\nfunction ")
            .find(|f| f.contains(" arrow "))
            .map(str::to_owned)
    };
    assert_eq!(arrow(text(&units[2])), arrow(text(&units[1])));
    // Both statement-offset forms, with literal offsets: `p.x;` keeps the statement start
    // (25:3, no `Ldar` today); `p.m();` and `this.a;` have the property offset (28:5, 4:8).
    let strict = SourceOpts::script(Strictness::Strict);
    for u in &arm_units(LDAR_T3, strict, &[Arm::Arm1, Arm::Arm2]) {
        assert!(has(u, "c7", "| 0 S 435 (25:3)"));
        assert!(has(u, "c8", "| 0 S 463 (28:5)"));
        assert!(has(u, "c1", "| 0 S 201 (4:8)"));
    }
    // Route LDAR-T5-CARRY-PINS (IC1 finding 5): the entry of a statement whose dead load is left
    // out goes to the next emitted instruction, which can be code of the next construct: the
    // loop update `i++` (k1), the finally epilogue (k2), the do-while condition `++i` (k3). T1
    // (no difference) shows that values and throw offsets do not change (INV-1, INV-4).
    let carry = "function k1(n) { var i; for (i = 0; i < n; i++) this; }\n\
                 function k2() { try { } finally { this; } }\n\
                 function k3(n) { var i = 0; do this; while (++i < n); }\n";
    for arm in [Arm::Arm1, Arm::Arm2] {
        let r = ldar_elision_differences(carry, sloppy, arm);
        assert!(
            r.differences.is_empty(),
            "carry {arm:?}: {:?}",
            r.differences
        );
    }
    let pins: &[(&str, &str)] = &[
        (
            "k1",
            "0 S> LdaZero\n1 Star r0\n3 Ldar a0\n5 E> TestLessThan r0, s0\n8 JumpIfFalse @20\n\
             10 S> Ldar r0\n12 E> Inc s1\n14 Star r0\n16 JumpLoop @3, [0], s2\n\
             20 LdaUndefined\n21 Return\n| 0 S 24 (1:25)\n| 5 E 36 (1:37)\n\
             | 10 S 48 (1:49)\n| 12 E 43 (1:44)",
        ),
        (
            "k2",
            "0 S> LdaCurrentContext\n1 Star r2\n3 LdaSmi [-1]\n5 Star r0\n7 Jump @14\n\
             9 Star r1\n11 LdaZero\n12 Star r0\n14 LdaTheHole\n15 SetPendingMessage\n\
             16 Star r3\n18 S> Ldar r3\n20 SetPendingMessage\n21 Ldar r0\n\
             23 SwitchOnSmi k0, [0]\n26 Jump @31\n28 Ldar r1\n30 E> ReThrow\n\
             31 LdaUndefined\n32 Return\n| 0 S 72 (2:17)\n| 18 S 90 (2:35)\n| 30 E 72 (2:17)",
        ),
        (
            "k3",
            "0 S> LdaZero\n1 Star r0\n3 S> Ldar r0\n5 E> Inc s0\n7 Star r0\n9 Ldar a0\n\
             11 E> TestLessThan r0, s1\n14 JumpIfFalse @20\n16 JumpLoop @3, [0], s2\n\
             20 LdaUndefined\n21 Return\n| 0 S 121 (3:22)\n| 3 S 131 (3:32)\n\
             | 5 E 144 (3:45)\n| 11 E 144 (3:45)",
        ),
    ];
    let units = arm_units(carry, sloppy, &[Arm::Arm1, Arm::Arm2]);
    for (arm, u) in ["arm 1", "arm 2"].iter().zip(&units) {
        for &(name, want) in pins {
            assert_eq!(arm_listing(u, name), want, "{arm} {name}");
        }
    }
}

// ---- STAR-DST (rule O13, the probe; DL M11-P3-PICK): the fused `Star` ----

/// The load of a fused opcode (`GetNamedPropertyStar` -> `GetNamedProperty`), or `None`.
fn star_pair_load(op: Opcode) -> Option<Opcode> {
    match op {
        Opcode::GetNamedPropertyStar => Some(Opcode::GetNamedProperty),
        Opcode::LdaCurrentContextSlotStar => Some(Opcode::LdaCurrentContextSlot),
        Opcode::LdaContextSlotStar => Some(Opcode::LdaContextSlot),
        _ => None,
    }
}

/// The loads of the family of rule O13 (1: the named load; 2: also the 2 context loads).
fn star_family_load(op: Opcode, family: u8) -> bool {
    match op {
        Opcode::GetNamedProperty => family >= 1,
        Opcode::LdaCurrentContextSlot | Opcode::LdaContextSlot => family >= 2,
        _ => false,
    }
}

/// `u` with `LdaContextSlot` for `LdaImmutableContextSlot`, and the same for the current context:
/// a fused load does not say that its slot never changes, so its pair has the plain form.
pub(crate) fn plain_context_loads(u: &ep9_bytecode::CompiledUnit) -> ep9_bytecode::CompiledUnit {
    let mut x = u.clone();
    for (f, from) in x.functions.iter_mut().zip(&u.functions) {
        for insn in ep9_bytecode::Instructions::new(&from.bytecode) {
            let insn = insn.expect("verified code decodes");
            let plain = match insn.opcode {
                Opcode::LdaImmutableContextSlot => Opcode::LdaContextSlot,
                Opcode::LdaImmutableCurrentContextSlot => Opcode::LdaCurrentContextSlot,
                _ => continue,
            };
            let prefix = usize::from(insn.scale != ep9_bytecode::OperandScale::Single);
            f.bytecode[insn.offset as usize + prefix] = plain as u8;
        }
    }
    x
}

/// One instruction of an expansion: the opcode, the operand values and, for a jump, the index
/// of its target.
struct StarInsn {
    op: Opcode,
    vals: Vec<i64>,
    target: Option<usize>,
}

/// The expansion of rule O13: `f` with each fused instruction replaced by its pair (the load
/// with the same operands, then `Star dst`). The code is encoded again as
/// `FunctionBuilder::finish` encodes it (each instruction at its smallest scale, jumps grown to
/// a fixpoint), and every code offset (jumps, jump tables, handler ranges, positions) moves
/// with its instruction. With no fused instruction, `f` itself. Returns the function and, for
/// each instruction of `f` (and its end), its first instruction index in the expansion.
pub(crate) fn star_dst_expand(f: &ep9_bytecode::Function) -> (ep9_bytecode::Function, Vec<usize>) {
    use ep9_bytecode::{Constant, OperandKind as K, OperandScale};
    let insns: Vec<ep9_bytecode::Instruction<'_>> = ep9_bytecode::Instructions::new(&f.bytecode)
        .map(|i| i.expect("verified code decodes"))
        .collect();
    let mut map = Vec::with_capacity(insns.len() + 1);
    let mut n = 0;
    for i in &insns {
        map.push(n);
        n += if star_pair_load(i.opcode).is_some() {
            2
        } else {
            1
        };
    }
    map.push(n);
    if n == insns.len() {
        return (f.clone(), map);
    }
    let code_len = f.bytecode.len() as u32;
    let index_of = |off: u32| -> usize {
        if off == code_len {
            insns.len()
        } else {
            insns
                .binary_search_by_key(&off, |i| i.offset)
                .expect("a code offset is an instruction start")
        }
    };
    let new_index = |off: u32| map[index_of(off)];
    let mut out: Vec<StarInsn> = Vec::with_capacity(n);
    for i in &insns {
        let vals: Vec<i64> = (0..i.operand_count()).map(|k| i.operand(k)).collect();
        match star_pair_load(i.opcode) {
            Some(load) => {
                let k = vals.len() - 1;
                out.push(StarInsn {
                    op: load,
                    vals: vals[..k].to_vec(),
                    target: None,
                });
                out.push(StarInsn {
                    op: Opcode::Star,
                    vals: vec![vals[k]],
                    target: None,
                });
            }
            None => out.push(StarInsn {
                op: i.opcode,
                vals,
                target: i.jump_target().map(new_index),
            }),
        }
    }
    // Scales: what the operands other than jumps need, then jumps grown to a fixpoint.
    let jump = |k: K| matches!(k, K::JumpFwd | K::JumpBack);
    let mut scales: Vec<OperandScale> = out
        .iter()
        .map(|x| {
            let mut s = OperandScale::Single;
            for (spec, &v) in x.op.info().operands.iter().zip(&x.vals) {
                if spec.kind.is_scalable() && !jump(spec.kind) {
                    s = s.max(if spec.kind.is_signed() {
                        OperandScale::for_signed(v as i32)
                    } else {
                        OperandScale::for_unsigned(v as u32)
                    });
                }
            }
            s
        })
        .collect();
    let mut offsets = vec![0u64; out.len() + 1];
    loop {
        for i in 0..out.len() {
            offsets[i + 1] = offsets[i] + out[i].op.info().size(scales[i]) as u64;
        }
        let mut changed = false;
        for i in 0..out.len() {
            if let Some(t) = out[i].target {
                let d = offsets[i].abs_diff(offsets[t]);
                let need = OperandScale::for_unsigned(u32::try_from(d).unwrap_or(u32::MAX));
                if need > scales[i] {
                    scales[i] = need;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut code = Vec::with_capacity(offsets[out.len()] as usize);
    for (i, x) in out.iter().enumerate() {
        if let Some(p) = Opcode::prefix_for(scales[i]) {
            code.push(p as u8);
        }
        code.push(x.op as u8);
        for (spec, &v) in x.op.info().operands.iter().zip(&x.vals) {
            let v = if jump(spec.kind) {
                offsets[i].abs_diff(offsets[x.target.expect("a jump")]) as i64
            } else {
                v
            };
            code.extend_from_slice(&(v as u32).to_le_bytes()[..spec.kind.size(scales[i])]);
        }
    }
    let new_off = |off: u32| offsets[new_index(off)] as u32;
    let mut g = f.clone();
    for i in &insns {
        if !i.opcode.info().flags.contains(OpcodeFlags::SWITCH) {
            continue;
        }
        for k in 0..i.operand_count() {
            if i.operand_kind(k) != K::Const {
                continue;
            }
            let c = i.operand(k) as usize;
            if let Some(Constant::JumpTable(t)) = f.constants.get(c) {
                let base = new_off(i.offset);
                let entries: Vec<u32> = t.iter().map(|e| new_off(i.offset + e) - base).collect();
                g.constants[c] = Constant::JumpTable(entries.into());
            }
        }
    }
    for h in &mut g.handlers {
        (h.start, h.end, h.target) = (new_off(h.start), new_off(h.end), new_off(h.target));
    }
    for p in &mut g.positions {
        p.bytecode_offset = new_off(p.bytecode_offset);
    }
    g.bytecode = code;
    (g, map)
}

/// `u` with every function expanded ([`star_dst_expand`]) and [`plain_context_loads`]. The
/// H24 R4 guard and LDAR-ELIDE T1 read the optimized unit through it, so they
/// hold with the fused default (rule O13 in [`super::regopt::DEFAULT`]; a fused instruction
/// equals its pair).
pub(crate) fn star_dst_expand_unit(u: &ep9_bytecode::CompiledUnit) -> ep9_bytecode::CompiledUnit {
    let mut x = plain_context_loads(u);
    for f in &mut x.functions {
        *f = star_dst_expand(f).0;
    }
    x
}

/// The result of [`star_dst_differences`].
#[derive(Default)]
pub(crate) struct StarReport {
    /// Broken invariants (INV-S1, INV-S2, INV-S4, INV-S7, the family); empty when the arm is
    /// correct.
    pub(crate) differences: Vec<String>,
    /// The fused instructions of the arm, per opcode name.
    pub(crate) fused: std::collections::BTreeMap<&'static str, usize>,
    /// The arm-0 pairs of the family (a load, then `Star`) that the arm did not fuse, per
    /// reason: "position" (an entry on the `Star`), "scale" (an operand above one byte),
    /// "other" (a label on the `Star`: B2).
    pub(crate) missed: std::collections::BTreeMap<&'static str, usize>,
}

/// The family of rule O13 of a T1 arm.
fn star_family(arm: Arm) -> u8 {
    match arm {
        Arm::Fuse(f) => f,
        Arm::Mutant(20) => 1,
        Arm::Mutant(_) => 2,
        _ => 0,
    }
}

/// T1 of STAR-DST: `src` with rule O13 off (`Mode::Fuse(0)`, the merged LDAR mode) and in
/// `arm` (`Mode::Fuse(1)`, `Mode::Fuse(2)` or a T2 mutant).
pub(crate) fn star_dst_differences(src: &str, opts: SourceOpts, arm: Arm) -> StarReport {
    match super::compile_modes(src, opts, &[Arm::Fuse(0), arm]) {
        Ok((units, _)) => star_dst_compare(units[0].unit(), units[1].unit(), star_family(arm)),
        Err(e) => StarReport {
            differences: vec![format!("compile: {e}")],
            ..StarReport::default()
        },
    }
}

/// T1 of STAR-DST: `Mode::Fuse(0)` (no fuse) against [`super::regopt::DEFAULT`] (the merged
/// form: rule O13 for family 2), both from one scope analysis (the corpus job and
/// [`star_dst_on_files`]). Arm 1 (family 1) is not shipped, so only the default is compared
/// here; one entry.
pub(crate) fn star_dst_both(src: &str, opts: SourceOpts) -> Vec<(Arm, StarReport)> {
    let arms = [Arm::Fuse(0), super::regopt::DEFAULT];
    let rep = match super::compile_modes(src, opts, &arms) {
        Ok((units, _)) => star_dst_compare(units[0].unit(), units[1].unit(), 2),
        Err(e) => StarReport {
            differences: vec![format!("compile: {e}")],
            ..StarReport::default()
        },
    };
    vec![(arms[1], rep)]
}

/// The checks of T1: arm 0 (`u0`) against an arm with the family `family` (`un`). Every fused
/// instruction expands to its pair, and then (a) the instruction list is the arm-0 list (jumps
/// by target index), (b) the jump targets, the jump-table targets in order, the handler ranges
/// and targets, the constants, the feedback slots, the frame size and the mapped-parameter list
/// are equal (INV-S1), (c) the position entries are the arm-0 entries: a fused instruction has
/// the entry of its load, the `Star` of the pair has none (INV-S4), (d) no label, jump target,
/// table entry, handler-range edge or position entry is on that `Star` (INV-S2), (e) no fused
/// instruction has a prefix, and the arm has no more prefixed instructions than arm 0
/// (INV-S7), (f) a family-1 arm has no context form; and the expanded bytes are the arm-0
/// bytes. (g) counts the arm-0 pairs of the family that the arm did not fuse, by reason.
fn star_dst_compare(
    u0: &ep9_bytecode::CompiledUnit,
    un: &ep9_bytecode::CompiledUnit,
    family: u8,
) -> StarReport {
    use ep9_bytecode::OperandScale;
    let (u0, un) = (&plain_context_loads(u0), &plain_context_loads(un));
    let mut rep = StarReport::default();
    if u0.functions.len() != un.functions.len() {
        rep.differences.push("function counts differ".into());
        return rep;
    }
    let decode = |f: &ep9_bytecode::Function| -> Vec<(u32, Opcode, OperandScale)> {
        ep9_bytecode::Instructions::new(&f.bytecode)
            .map(|i| {
                let i = i.expect("verified code decodes");
                (i.offset, i.opcode, i.scale)
            })
            .collect()
    };
    for (fi, (f0, fnn)) in u0.functions.iter().zip(&un.functions).enumerate() {
        let tag = |d: String| format!("f{fi}: {d}");
        let mut dd: Vec<String> = Vec::new();
        let (c0, cn) = (decode(f0), decode(fnn));
        // (e), (f): the fused instructions of the arm.
        let mut fused_at = Vec::new();
        for (k, &(off, op, scale)) in cn.iter().enumerate() {
            let Some(load) = star_pair_load(op) else {
                continue;
            };
            fused_at.push(k);
            *rep.fused.entry(op.name()).or_default() += 1;
            if scale != OperandScale::Single {
                dd.push(tag(format!("{op:?} at {off} has a prefix (INV-S7)")));
            }
            if !star_family_load(load, family) {
                dd.push(tag(format!("{op:?} at {off} is not in family {family}")));
            }
        }
        let prefixed = |c: &[(u32, Opcode, OperandScale)]| {
            c.iter().filter(|x| x.2 != OperandScale::Single).count()
        };
        if prefixed(&cn) > prefixed(&c0) {
            dd.push(tag(format!(
                "more prefixed instructions ({} > {}, INV-S7)",
                prefixed(&cn),
                prefixed(&c0)
            )));
        }
        let (fe, map) = star_dst_expand(fnn);
        let (x0, xe) = (t1_decode(f0), t1_decode(&fe));
        // The offsets of a decoded function grow, so a binary search finds the one index that
        // the linear search found.
        let index = |code: &[T1Insn], f: &ep9_bytecode::Function, off: u32| -> Option<usize> {
            if off as usize == f.bytecode.len() {
                Some(code.len())
            } else {
                code.binary_search_by_key(&off, |i| i.off).ok()
            }
        };
        // (a) the instruction list, jumps and tables by target index.
        let listing = |code: &[T1Insn], f: &ep9_bytecode::Function| -> Vec<String> {
            code.iter()
                .map(|i| {
                    let t: Vec<Option<usize>> =
                        i.table.iter().map(|&o| index(code, f, o)).collect();
                    format!(
                        "{} -> {:?} {t:?}",
                        i.text,
                        i.target.map(|o| index(code, f, o))
                    )
                })
                .collect()
        };
        let (l0, le) = (listing(&x0, f0), listing(&xe, &fe));
        if l0 != le {
            let at = l0
                .iter()
                .zip(&le)
                .position(|(a, b)| a != b)
                .unwrap_or(l0.len().min(le.len()));
            dd.push(tag(format!(
                "instructions differ at {at} (INV-S1): arm 0 {:?}, expanded {:?}",
                l0.get(at),
                le.get(at)
            )));
        }
        // (b) the side tables.
        let handlers = |code: &[T1Insn], f: &ep9_bytecode::Function| -> Vec<String> {
            f.handlers
                .iter()
                .map(|h| {
                    format!(
                        "{:?} {:?} {:?} {:?} {:?}",
                        index(code, f, h.start),
                        index(code, f, h.end),
                        index(code, f, h.target),
                        h.context,
                        h.kind
                    )
                })
                .collect()
        };
        if handlers(&x0, f0) != handlers(&xe, &fe) {
            dd.push(tag("handler ranges differ (INV-S1)".into()));
        }
        if !same_constants(&f0.constants, &fe.constants) {
            dd.push(tag("constants differ (INV-S1)".into()));
        }
        if f0.feedback_slots != fnn.feedback_slots {
            dd.push(tag("feedback slots differ (INV-S1, D2)".into()));
        }
        if f0.register_count != fnn.register_count || f0.mapped_parameters != fnn.mapped_parameters
        {
            dd.push(tag("frame size or mapped parameters differ (INV-S1)".into()));
        }
        // (c) the position entries by instruction index.
        let entries = |code: &[T1Insn], f: &ep9_bytecode::Function| -> Vec<String> {
            f.positions
                .iter()
                .map(|p| {
                    format!(
                        "{:?} {} {}",
                        index(code, f, p.bytecode_offset),
                        p.source_offset,
                        p.is_statement
                    )
                })
                .collect()
        };
        if entries(&x0, f0) != entries(&xe, &fe) {
            dd.push(tag("position entries differ (INV-S4)".into()));
        }
        // (d) nothing is on the `Star` of a fused pair in arm 0.
        let labels = t1_labels(f0, &x0);
        let e0 = t1_entries(f0);
        for &k in &fused_at {
            let Some(star) = x0.get(map[k] + 1) else {
                continue;
            };
            if labels.contains(&star.off) {
                dd.push(tag(format!(
                    "a label is on the Star at {} (INV-S2)",
                    star.off
                )));
            }
            if e0.all.contains(&star.off) {
                dd.push(tag(format!(
                    "a position entry is on the Star at {} (INV-S2)",
                    star.off
                )));
            }
        }
        // The expanded function is the arm-0 function, byte for byte.
        if dd.is_empty() && fe != *f0 {
            dd.push(tag("the expansion differs from arm 0 (INV-S1)".into()));
        }
        rep.differences.extend(dd);
        // (g) the arm-0 pairs of the family that the arm did not fuse.
        let fused_pairs: std::collections::BTreeSet<usize> =
            fused_at.iter().map(|&k| map[k]).collect();
        for j in 0..c0.len().saturating_sub(1) {
            let ((_, load, s0), (star_off, next, s1)) = (c0[j], c0[j + 1]);
            if next != Opcode::Star || !star_family_load(load, family) || fused_pairs.contains(&j) {
                continue;
            }
            let why = if e0.all.contains(&star_off) {
                "position"
            } else if s0 != OperandScale::Single || s1 != OperandScale::Single {
                "scale"
            } else {
                "other"
            };
            *rep.missed.entry(why).or_default() += 1;
        }
    }
    rep
}

/// The STAR-DST cases of the design (PK section 4.2 tests (2), (3), (5); SD section 10): named
/// loads into temporaries and bindings, chains, context loads at depth 0, 1 and 2, loads at a
/// label, a statement position, inside handler ranges, a generator, and a wide frame.
const STAR_CASES: &[(&str, Mode, &str)] = &[
    (
        "named",
        Sloppy,
        "function n1(a) { var x = a.b; return x; } function n2(a) { return a.b.c.d; } \
         function n3() { return this.a + this.b; } function n4(a) { f(a.b); } \
         function n5(a, b) { b = a.x; return b; } function n6(a) { return a.p ? a.q : a.r; }",
    ),
    (
        "contexts",
        Sloppy,
        "function c1() { var o = 1; function g() { var t = o; return t; } return g; } \
         function c2() { var o = 1; function m() { var w = 2; \
         function d() { var t = o; var u = w; return t + u; } return d; } return m; } \
         function c3() { var o = null; return function () { return o.p; }; }",
    ),
    (
        "positions",
        Sloppy,
        "function p1(a) { var x = a.b;\n var y = a.c; return x + y; } \
         function p2(a) { a.b;\n var y = a; return y; } function p3(a, q) { q = a.b; q.c; }",
    ),
    (
        "handlers",
        Sloppy,
        "function h1(a) { try { var x = a.b; return x; } catch (e) { return e.m; } } \
         function h2(a) { var x; try { x = a.b; } finally { x = a.c; } return x; } \
         function h3(a) { for (var k of a.list) { var v = k.p; } return v; }",
    ),
    (
        "generator",
        Sloppy,
        "function* g1(a) { var x = a.b; yield x.c; return a.d; } \
         async function g2(a) { var x = await a.b; return x.c; }",
    ),
];

/// A function with 300 named locals: the loads into `v299` need a `Wide` `Star` (B4).
fn star_wide_case() -> String {
    let mut s = String::from("function w(a) { ");
    for i in 0..300 {
        s.push_str(&format!("var v{i} = a.p{i}; "));
    }
    s.push_str("return v299 + v0; }");
    s
}

/// T1 of STAR-DST on every golden case, the LDAR-ELIDE cases, the STAR-DST cases and a wide
/// frame, in the default (the merged form): no difference. The cases fuse each of the 3
/// opcodes, and keep pairs for the reasons "position" (B3) and "scale" (B4).
#[test]
fn star_dst_differential() {
    let mut failures = Vec::new();
    let mut fused: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut missed: std::collections::BTreeMap<&str, usize> = Default::default();
    let wide = star_wide_case();
    let extra: Vec<(&str, Mode, &str)> = vec![
        ("t3", Strict, LDAR_T3),
        ("mov", Sloppy, LDAR_MOV),
        ("wide", Sloppy, &wide),
    ];
    for &(name, mode, src) in CASES.iter().chain(STAR_CASES).chain(&extra) {
        for (arm, r) in star_dst_both(src, mode.opts()) {
            for d in r.differences {
                failures.push(format!("{name} {arm:?}: {d}"));
            }
            for (k, n) in r.fused {
                *fused.entry(k).or_default() += n;
            }
            for (k, n) in r.missed {
                *missed.entry(k).or_default() += n;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The exact counts: each of the 3 opcodes fuses, and a pair that is not fused has a
    // reason. B4 keeps the pairs of the wide frame ("scale"); B2 keeps a pair at a label
    // ("other"). No pair of these cases has a position entry on its `Star` (the
    // octane-typescript dump has none either). A lost fusion moves a pair from `fused` to
    // "other", so both counts are pinned: a change of the cases or of codegen updates them.
    let want: std::collections::BTreeMap<&str, usize> = [
        ("GetNamedPropertyStar", 246),
        ("LdaContextSlotStar", 1),
        ("LdaCurrentContextSlotStar", 51),
    ]
    .into();
    assert_eq!(fused, want, "the fused instructions");
    let want: std::collections::BTreeMap<&str, usize> = [("other", 1), ("scale", 172)].into();
    assert_eq!(missed, want, "the pairs that are not fused, per reason");
}

/// A named load whose `dst` is its object register (`p = p.x`; the goldens hold 31 lines of the
/// form `GetNamedPropertyStar rN, k, s, rN`): the default fuses it, with the object and `dst`
/// the same register, and its expansion is the arm-0 pair (no difference, no pair left).
#[test]
fn star_dst_aliased_load_is_fused() {
    let src = "function a(p) { p = p.x; return p; }";
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    let units = arm_units(src, sloppy, &[super::regopt::DEFAULT]);
    let text = arm_listing(&units[0], "a");
    assert!(
        text.contains("GetNamedPropertyStar a0, k0, s0, a0\n"),
        "{text}"
    );
    let (_, rep) = star_dst_both(src, sloppy).remove(0);
    assert!(rep.differences.is_empty(), "{:?}", rep.differences);
    let want: std::collections::BTreeMap<&str, usize> = [("GetNamedPropertyStar", 1)].into();
    assert_eq!(rep.fused, want, "{text}");
    assert!(rep.missed.is_empty(), "{:?}\n{text}", rep.missed);
}

/// A wide load: 300 names come first, so `a.q` has a name constant past 255 and its `Star`
/// a one-byte `dst` (`x` is r0).
fn star_wide_load_case() -> String {
    let mut s = String::from("function w(a) { var x; f(");
    for i in 0..300 {
        s.push_str(&format!("a.p{i}, "));
    }
    s.push_str("0); x = a.q; return x; }");
    s
}

/// A script unit of one function made by the register optimizer in `mode` (STAR-DST T2 at the
/// replay level): r0 and r1 are bindings, `body` emits the code, then `LdaUndefined`,
/// `Return`.
fn star_emitted(
    mode: Arm,
    body: impl FnOnce(&mut super::regopt::Emitter),
) -> ep9_bytecode::CompiledUnit {
    use ep9_bytecode::{CodeKind, FunctionId, FunctionMeta, UnitBuilder, UnitOptions};
    let src = "0123456789";
    let mut e = super::regopt::Emitter::new(
        FunctionMeta::entry(CodeKind::Script, false, src.len() as u32),
        2,
        mode,
    );
    body(&mut e);
    e.lda_undefined().return_();
    let code = e.finish().unwrap_or_else(|err| panic!("{err}"));
    let mut u = UnitBuilder::new(
        src,
        UnitOptions {
            code_kind: CodeKind::Script,
            strict: false,
            typescript: None,
            engine_build_id: [0; 16],
            embed_source: false,
        },
    );
    u.set_function(FunctionId(0), code);
    u.finish()
        .unwrap_or_else(|err| panic!("{err}"))
        .into_inner()
}

/// The T2 replay cases: (name, body).
type StarBody = fn(&mut super::regopt::Emitter);

fn star_bodies() -> Vec<(&'static str, StarBody)> {
    use ep9_bytecode::{FeedbackSlotKind, HandlerKind, Register};
    fn load(e: &mut super::regopt::Emitter) {
        let k = e.text_constant("b");
        let s = e.feedback_slot(FeedbackSlotKind::LoadNamed);
        e.get_named_property(Register::RECEIVER, k, s);
    }
    vec![
        // A handler-range start between the load and its `Star` (SC a3).
        ("range start", |e| {
            let (start, end, target, done) =
                (e.new_label(), e.new_label(), e.new_label(), e.new_label());
            let ctx = Register::local(1);
            e.lda_current_context().star(ctx);
            load(e);
            e.bind(start);
            e.star(Register::local(0));
            load(e);
            e.bind(end);
            e.jump(done);
            e.bind(target);
            e.bind(done);
            e.add_handler(start, end, target, ctx, HandlerKind::Caught);
        }),
        // A handler-range end between the load and its `Star`.
        ("range end", |e| {
            let (start, end, target, done) =
                (e.new_label(), e.new_label(), e.new_label(), e.new_label());
            let ctx = Register::local(1);
            e.lda_current_context().star(ctx);
            e.bind(start);
            load(e);
            e.bind(end);
            e.star(Register::local(0));
            e.jump(done);
            e.bind(target);
            e.bind(done);
            e.add_handler(start, end, target, ctx, HandlerKind::Caught);
        }),
        // A statement position between the load and its `Star` into a temporary: the transfer
        // is emitted with the entry (O9).
        ("statement", |e| {
            let t = e.new_register();
            load(e);
            e.set_statement_position(5);
            e.star(t);
            e.lda_smi(1);
            e.ldar(t);
            e.star(Register::local(0));
        }),
        // A carried statement position: the owed `Ldar r1` of a statement after the load.
        ("carried", |e| {
            let t = e.new_register();
            load(e);
            e.star(t);
            e.set_statement_position(5);
            e.ldar(Register::local(1));
            e.star(Register::local(0));
            e.ldar(t);
            e.star(Register::local(1));
        }),
    ]
}

/// `function f(a, p) { var u; u = (a.b, p); return u; }`: the dead load `a.b`, then the owed
/// `Ldar p`, which rule O2 emits before the `Star u` (PK section 4.2 test (3)).
const STAR_OWED: &str = "function f(a, p) { var u; u = (a.b, p); return u; }";

/// T2 of STAR-DST: each mutant (`Mode::Mutant(11..=20)`) breaks one rule of O13, and T1 finds
/// it with its own reason. The correct arms pass on the same inputs.
#[test]
fn star_dst_mutants_fail() {
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    let strict = SourceOpts::script(Strictness::Strict);
    let wide = star_wide_case();
    let wide_load = star_wide_load_case();
    let fails = |m: u8, src: &str, opts: SourceOpts, needle: &str| {
        let d = star_dst_differences(src, opts, Arm::Mutant(m)).differences;
        assert!(d.iter().any(|d| d.contains(needle)), "mutant {m}: {d:?}");
    };
    let bodies = star_bodies();
    let body = |name: &str| bodies.iter().find(|b| b.0 == name).expect("a body").1;
    let replay_fails = |m: u8, name: &str, needle: &str| {
        let b = body(name);
        let (u0, un) = (
            star_emitted(Arm::Fuse(0), b),
            star_emitted(Arm::Mutant(m), b),
        );
        let d = star_dst_compare(&u0, &un, star_family(Arm::Mutant(m))).differences;
        assert!(
            d.iter().any(|d| d.contains(needle)),
            "mutant {m} {name}: {d:?}"
        );
    };
    // 11: B2 is not tested: the fuse crosses a jump target (t3: the loop of c14).
    fails(11, LDAR_T3, strict, "a label is on the Star");
    // 12, 13: B2 is not tested at a handler-range start or end (SC a3): the range moves.
    replay_fails(12, "range start", "handler ranges differ");
    replay_fails(13, "range end", "handler ranges differ");
    // 14: B3 is not tested: the statement entry of the `Star` goes to the next instruction.
    replay_fails(14, "statement", "position entries differ");
    // 15, 16: B4 is not tested for the load (a name constant past 255) or for `dst` (a local
    // past r127): the fused instruction has a prefix.
    fails(15, &wide_load, sloppy, "has a prefix (INV-S7)");
    fails(16, &wide, sloppy, "has a prefix (INV-S7)");
    // 17: a carried statement position forced onto each `Star` (PK test (2), replay level):
    // B3 keeps every pair, with the entry on the `Star`; T1 sees the added entries.
    for src in [STAR_OWED, wide.as_str()] {
        fails(17, src, sloppy, "position entries differ");
        let r = star_dst_differences(src, sloppy, Arm::Mutant(17));
        assert!(r.fused.is_empty(), "mutant 17 fused {:?}", r.fused);
    }
    // 18: the owed `Ldar` after the fused instruction (the O2 order; PK test (3)): `u` gets
    // `a.b`, not `p`.
    fails(18, STAR_OWED, sloppy, "instructions differ");
    // 19: the fused instruction stores to another register.
    fails(19, &wide, sloppy, "instructions differ");
    // 20: family 1 fuses a context load.
    fails(
        20,
        "function c1() { var o = 1; function g() { var t = o; return t; } return g; }",
        sloppy,
        "is not in family 1",
    );
    // The correct arms pass on the same inputs, and fuse there.
    for src in [LDAR_T3, STAR_OWED, wide.as_str(), wide_load.as_str()] {
        for (arm, r) in star_dst_both(src, strict) {
            assert!(r.differences.is_empty(), "{arm:?}: {:?}", r.differences);
        }
    }
    for (name, b) in &bodies {
        let u0 = star_emitted(Arm::Fuse(0), *b);
        for f in [1, 2] {
            let r = star_dst_compare(&u0, &star_emitted(Arm::Fuse(f), *b), f);
            assert!(
                r.differences.is_empty(),
                "{name} family {f}: {:?}",
                r.differences
            );
        }
    }
}

/// PK section 4.2 tests (2), (3) and (5) at the front end: a statement position on the `Star`
/// (replay level) keeps the pair with the entry on the `Star`; an owed `Ldar` between the load
/// and the `Star` keeps the pair; `f(a.b)` with the fused load keeps the position entry (the
/// throw location) of the load.
#[test]
fn star_dst_keeps_the_pair_for_a_position_and_an_owed_load() {
    let sloppy = SourceOpts::script(Strictness::Sloppy);
    // (2): the statement body (B3): the pair, with the statement entry on the `Star`.
    let bodies = star_bodies();
    let stmt = bodies.iter().find(|b| b.0 == "statement").unwrap().1;
    let u = star_emitted(Arm::Fuse(2), stmt);
    let f = &u.functions[0];
    let star = ep9_bytecode::Instructions::new(&f.bytecode)
        .map(Result::unwrap)
        .find(|i| i.opcode == Opcode::Star)
        .expect("the Star stays");
    assert!(
        f.positions
            .iter()
            .any(|p| p.bytecode_offset == star.offset && p.is_statement),
        "{}",
        ep9_bytecode::disassemble(&u)
    );
    // (3): the owed `Ldar a1` between the load and `Star r0`.
    let units = arm_units(STAR_OWED, sloppy, &[Arm::Fuse(2)]);
    let text = arm_listing(&units[0], "f");
    assert!(
        text.contains("GetNamedProperty a0, k0, s0\n4 Ldar a1\n6 Star r0\n")
            && !text.contains("PropertyStar"),
        "{text}"
    );
    // (5): `f(a.b)`: the fused load has the entry of the arm-0 load.
    let src = "function d1(a) { f(a.b); }";
    let units = arm_units(src, sloppy, &[Arm::Fuse(0), Arm::Fuse(2)]);
    let (t0, t2) = (arm_listing(&units[0], "d1"), arm_listing(&units[1], "d1"));
    assert!(
        t2.contains("5 E> GetNamedPropertyStar a0, k1, s1, r1\n"),
        "{t2}"
    );
    let entries = |t: &str| {
        t.lines()
            .filter(|l| l.starts_with('|'))
            .map(|l| l.split_whitespace().skip(2).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
    };
    assert_eq!(entries(&t0), entries(&t2), "{t0}\n--\n{t2}");
    assert!(
        star_dst_differences(src, sloppy, Arm::Fuse(2))
            .differences
            .is_empty()
    );
}

/// T1 of STAR-DST on the script files named in `EP9_STAR_DST_FILES` (`:`-separated, sloppy
/// scripts), in the default; prints the fused sites and the pairs kept by reason. On demand:
///
/// ```text
/// EP9_STAR_DST_FILES=a.js:b.js cargo test -p ep9_frontend --release --lib star_dst_on_files -- --ignored --nocapture
/// ```
#[test]
#[ignore = "on demand: needs EP9_STAR_DST_FILES"]
fn star_dst_on_files() {
    let files = std::env::var("EP9_STAR_DST_FILES").unwrap_or_default();
    let mut failures = Vec::new();
    for path in files.split(':').filter(|p| !p.is_empty()) {
        let src = std::fs::read_to_string(path).expect("read the file");
        for (arm, r) in star_dst_both(&src, SourceOpts::script(Strictness::Sloppy)) {
            println!(
                "{path} {arm:?}: {} differences, fused {:?}, kept pairs {:?}",
                r.differences.len(),
                r.fused,
                r.missed
            );
            failures.extend(
                r.differences
                    .into_iter()
                    .map(|d| format!("{path} {arm:?}: {d}")),
            );
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---- Reference order (M3C-3): key once, super base, delete super, strict store ----

/// The opcodes and runtime ids of function `f` of `unit`, by name.
fn op_names(unit: &VerifiedUnit, f: usize) -> Vec<String> {
    use ep9_bytecode::{Instructions, RuntimeId};
    Instructions::new(&unit.unit().functions[f].bytecode)
        .map(|i| i.expect("verified code decodes"))
        .map(|i| match i.opcode {
            Opcode::CallRuntime => match RuntimeId::from_u16(i.unsigned(0) as u16) {
                Some(r) => r.info().name.to_owned(),
                None => "CallRuntime ?".to_owned(),
            },
            op => format!("{op:?}"),
        })
        .collect()
}

/// `o[k] op= v`, `o[k] &&= v` and `o[k]++` convert an object key once, before the read
/// (GetValue step 3.c; `key_once.rs`): one `ToName` behind a `JumpIfJSReceiver`. A key that
/// is never an object gets no check: an operator result, a literal, or a register local that
/// this function sets only to such values. A plain `o[k] = v` converts once anyway (in
/// `SetKeyedProperty`), so it gets no check either.
#[test]
fn keyed_read_write_targets_convert_an_object_key_once() {
    for (src, checks) in [
        ("function f(o, k) { o[k] += 1; }", 1),
        ("function f(o, k) { o[k]++; }", 1),
        ("function f(o, k) { return o[k] ??= 1; }", 1),
        ("function f(o, k) { o[k] -= 1; o[k] &&= 2; }", 2),
        ("function f(o, k) { o[k] = 1; }", 0),
        (
            "function f(o) { o['a' + 1] += 1; o[1]++; o[`t`] ||= 2; o[-1] *= 2; }",
            0,
        ),
        (
            "function f(o) { for (let i = 0; i < 2; i++) o[i] *= 2; }",
            0,
        ),
        ("function f(o, x) { var k = 'a'; k += x; o[k]--; }", 0),
        ("function f(o, x) { let k = 1; k = x; o[k]--; }", 1),
        ("function f(o, x) { let k = 1; [k] = x; o[k]--; }", 1),
        ("function f(o, x) { for (const k of x) o[k] += 1; }", 1),
        ("function f(o) { for (const k in o) o[k] += 1; }", 0),
        ("function f(o) { var k = 1; o[k] += 1; return () => k; }", 1),
        ("function f(o) { o[{}] += 1; }", 1),
        ("function f(o, k) { o.x += 1; o[k.x]++; }", 1),
        // A body `var` starts with its parameter's value or with the arguments object.
        ("function f(o, k = 0) { var k; o[k] += 1; }", 1),
        (
            "function f(o, q = 0) { var arguments; o[arguments] += 1; }",
            1,
        ),
        ("function f(o) { var arguments; o[arguments] += 1; }", 1),
    ] {
        let unit = compile_case(Sloppy, src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let ops = op_names(&unit, 1);
        // Each check is one `ToName` behind a `JumpIfJSReceiver` (an iterator step has its
        // own `JumpIfJSReceiver`).
        let to_name = ops.iter().filter(|o| *o == "ToName").count();
        let receiver = ops.iter().filter(|o| *o == "JumpIfJSReceiver").count();
        assert_eq!(to_name, checks, "{src}: {ops:?}");
        assert!(receiver >= checks, "{src}: {ops:?}");
    }
}

/// A `super` member target that is read or written after other code keeps the base it has
/// at the reference (`pin_super_base`, expr.rs): GetSuperConstructor of the home object. Each
/// later read or store checks that the home object's prototype is still that base
/// (`super_base_check`: GetSuperConstructor, TestReferenceEqual); only when it moved does a
/// new object with the base as prototype take the place of the home object
/// (CreateEmptyObjectLiteral, SetPrototypeInLiteral, after the JumpIfTrue). A named read right
/// after the reference needs no check. A keyed read checks for a null base before ToName
/// (GetValue step 3.a before 3.c). A store whose value runs no code, and a plain read, need
/// no base.
#[test]
fn super_targets_keep_the_base() {
    let src = "({ a() { super.x = v(); }, b() { super[k] += 1; }, c() { super.x++; }, \
               d() { [super.x] = v; }, e() { super.x = 1; }, f() { return super[k]; }, \
               g() { super.x ??= v(); }, h() { return super[k]--; } });";
    let unit = compile_case(Sloppy, src).unwrap();
    for (f, checks) in [
        (1, 1),
        (2, 2),
        (3, 1),
        (4, 1),
        (5, 0),
        (6, 0),
        (7, 1),
        (8, 2),
    ] {
        let ops = op_names(&unit, f);
        let count = |name: &str| ops.iter().filter(|o| *o == name).count();
        let pinned = checks > 0;
        // A check compares the prototype read now with the base (an iterator close has its own
        // TestReferenceEqual, so only this form counts).
        let compares = ops
            .windows(3)
            .filter(|w| w == &["GetSuperConstructor", "Ldar", "TestReferenceEqual"])
            .count();
        assert_eq!(
            (
                count("GetSuperConstructor"),
                compares,
                count("SetPrototypeInLiteral"),
                count("CreateEmptyObjectLiteral"),
            ),
            (usize::from(pinned) + checks, checks, checks, checks),
            "function {f}: {ops:?}"
        );
        // No allocation before the check: each CreateEmptyObjectLiteral follows a JumpIfTrue.
        for (i, o) in ops.iter().enumerate() {
            if o == "CreateEmptyObjectLiteral" {
                assert_eq!(ops[i - 1], "JumpIfTrue", "function {f}: {ops:?}");
            }
        }
        // A keyed read: the null base jumps over ToName.
        if let Some(t) = ops.iter().position(|o| o == "ToName") {
            assert!(
                ops[..t].iter().any(|o| o == "JumpIfNull"),
                "function {f}: {ops:?}"
            );
        }
    }
}

/// `delete super.x` and `delete super[k]` compile (they were `unsupported`): `this` is read
/// (a hole check in a derived constructor), the key expression runs, then
/// `ThrowReferenceErrorIfHole "super"` throws. No delete runs.
#[test]
fn delete_super_throws_a_reference_error() {
    let src = "({ a() { return delete super.x; }, b(k) { return delete super[k()]; } }); \
               class B extends Object { constructor() { delete super.x; super(); } }";
    let unit = compile_case(Sloppy, src).unwrap();
    for f in 1..=3 {
        let ops = op_names(&unit, f);
        assert!(
            ops.iter().any(|o| o == "ThrowReferenceErrorIfHole"),
            "{ops:?}"
        );
        assert!(!ops.iter().any(|o| o.starts_with("Delete")), "{ops:?}");
    }
    let calls = |f: usize| {
        op_names(&unit, f)
            .iter()
            .filter(|o| o.starts_with("Call"))
            .count()
    };
    assert_eq!(calls(2), 1, "the key expression runs");
    assert!(
        op_names(&unit, 3)
            .iter()
            .any(|o| o == "ThrowSuperNotCalledIfHole")
    );
}

/// In strict code, `x = v()` where no scope declares `x` resolves `x` before `v()`
/// (ResolveLookupSlot): PutValue to a reference that was unresolvable throws even if `v()`
/// makes the global (StoreLookupSlotResolved, after JumpIfNull). A reference that resolved
/// takes StaGlobal and its IC in a strict function (`store_global_resolved`, lookup.rs); a
/// class computed key in sloppy code takes only the resolved store (StaGlobal would be
/// sloppy there). A value that runs no code (a literal, a function, or an operator on literals
/// and register locals that are never objects: `primitive_without_code`), a compound
/// assignment (its read throws first) and sloppy code keep `StaGlobal` alone.
#[test]
fn strict_stores_to_undeclared_names_resolve_first() {
    for (mode, src, f, early, sta) in [
        (Strict, "x = f();", 0, true, true),
        (Strict, "[x] = f();", 0, true, true),
        (Strict, "({ x } = f());", 0, true, true),
        (Strict, "var y = (x = f());", 0, true, true),
        (Strict, "x = 1;", 0, false, true),
        (Strict, "x = `a${1 + 2}` + -3;", 0, false, true),
        (Strict, "x += f();", 0, false, true),
        (Strict, "var x; x = f();", 0, false, true),
        (Sloppy, "x = f();", 0, false, true),
        (Sloppy, "(class { [x = f()]() {} });", 0, true, false),
        (Sloppy, "(class { [x = 1 + 2]() {} });", 0, true, false),
        (
            Strict,
            "function g() { let i = 1; x = i + 1; }",
            1,
            false,
            true,
        ),
        (
            Strict,
            "function g() { for (let i = 0; i < 2; i++) x = i * 2 || i; }",
            1,
            false,
            true,
        ),
        (Strict, "function g(p) { x = p + 1; }", 1, true, true),
        (
            Strict,
            "function g() { let i = {}; x = i + 1; }",
            1,
            true,
            true,
        ),
        (
            Strict,
            "function g() { var i = 1; x = i in i; }",
            1,
            true,
            true,
        ),
    ] {
        let unit = compile_case(mode, src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let ops = op_names(&unit, f);
        let has = |name: &str| ops.iter().any(|o| o == name);
        assert_eq!(
            (
                has("ResolveLookupSlot"),
                has("StoreLookupSlotResolved"),
                has("StaGlobal"),
            ),
            (early, early, sta),
            "{src}: {ops:?}"
        );
        if early && sta {
            let null = ops.iter().position(|o| o == "JumpIfNull").expect(src);
            let store = ops.iter().position(|o| o == "StaGlobal").expect(src);
            assert!(null < store, "{src}: {ops:?}");
        }
    }
}

// ---- The duplicate-key check of object literals (N0B-7, literal.rs `SeenKeys`) ----

/// The string `k` of the constant pool of function 0.
fn constant_text(unit: &VerifiedUnit, k: ep9_bytecode::ConstIndex) -> String {
    let Some(ep9_bytecode::Constant::String(s)) = unit.unit().functions[0].constants.get(k.index())
    else {
        panic!("constant {k:?} is not a string");
    };
    String::from_utf16_lossy(&unit.unit().string(*s).to_utf16())
}

/// The boilerplate keys of the object literal `literal` (a script of one expression), and the
/// operations that define its other properties, in code order.
fn object_literal(literal: &str) -> (Vec<String>, Vec<&'static str>) {
    let src = format!("var x = 0; ({literal});");
    let unit = compile_case(Sloppy, &src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let f = &unit.unit().functions[0];
    let boilerplates: Vec<Vec<String>> = f
        .constants
        .iter()
        .filter_map(|c| match c {
            ep9_bytecode::Constant::ObjectBoilerplate(p) => {
                Some(p.iter().map(|&(k, _)| constant_text(&unit, k)).collect())
            }
            _ => None,
        })
        .collect();
    assert!(boilerplates.len() <= 1, "{src}: {boilerplates:?}");
    let define = [
        "DefineNamedOwnProperty",
        "DefineKeyedOwnPropertyInLiteral",
        "SetPrototypeInLiteral",
        "DefineAccessorInLiteral",
    ];
    let ops = op_names(&unit, 0);
    let rest = ops
        .iter()
        .filter_map(|o| define.iter().copied().find(|d| d == o))
        .collect();
    let keys = boilerplates.into_iter().next().unwrap_or_default();
    // The literal is one `CreateObjectLiteral`, also as an array element; a literal that is a
    // constant in an array has none (the array boilerplate holds it).
    let creates = ops.iter().filter(|o| *o == "CreateObjectLiteral").count();
    let constant_element = literal.starts_with('[') && !keys.is_empty() && creates == 0;
    assert!(constant_element || creates == usize::from(!keys.is_empty()));
    (keys, rest)
}

/// The boilerplate of an object literal holds the properties up to the first key that is there
/// already, is `__proto__`, is computed or is an accessor; code defines the others. A repeated
/// key is found as the 2nd key and after many keys.
#[test]
fn object_literal_keys() {
    const NAMED: &str = "DefineNamedOwnProperty";
    const KEYED: &str = "DefineKeyedOwnPropertyInLiteral";
    const PROTO: &str = "SetPrototypeInLiteral";
    const ACCESSOR: &str = "DefineAccessorInLiteral";
    let named = |n: usize| -> Vec<String> { (0..n).map(|i| format!("a{i}")).collect() };
    // (the literal, its boilerplate keys, the operations after it)
    let mut cases: Vec<(String, Vec<String>, Vec<&str>)> = Vec::new();
    // A repeat as key `at` (1 = the first key) of the first key or of the key before it, then
    // one more key.
    for at in [2, 16, 17, 18, 31, 32, 33, 34, 35, 80] {
        let keys = named(at - 1);
        let list: Vec<String> = keys.iter().map(|k| format!("{k}: 1")).collect();
        let list = list.join(", ");
        for again in [0, at - 2] {
            cases.push((
                format!("{{{list}, a{again}: 2, z: 3}}"),
                keys.clone(),
                vec![NAMED, NAMED],
            ));
        }
        // No repeat: every key is in the boilerplate.
        cases.push((format!("{{{list}}}"), keys, vec![]));
    }
    let fixed: &[(&str, &[&str], &[&str])] = &[
        ("{}", &[], &[]),
        ("{'1': 0, 1: 1}", &["1"], &[NAMED]),
        ("{1: 0, 0x1: 1}", &["1"], &[NAMED]),
        ("{0x1: 0, '1': 1}", &["1"], &[NAMED]),
        ("{1.0: 0, '1': 1}", &["1"], &[NAMED]),
        ("{'1.0': 0, 1.0: 1}", &["1.0", "1"], &[]),
        ("{'': 0, '': 1}", &[""], &[NAMED]),
        // A Latin-1 key and a two-byte key; the repeat is spelled with an escape.
        (
            "{'caf\u{e9}': 0, 'caf\u{20ac}': 1, caf\\u00e9: 2}",
            &["caf\u{e9}", "caf\u{20ac}"],
            &[NAMED],
        ),
        (
            "{'caf\u{20ac}': 0, caf\u{e9}: 1, 'caf\\u20ac': 2}",
            &["caf\u{20ac}", "caf\u{e9}"],
            &[NAMED],
        ),
        ("{a: 0, [x]: 1, b: 2}", &["a"], &[KEYED, NAMED]),
        ("{a: 0, ['b']: 1, a: 2}", &["a"], &[NAMED, NAMED]),
        (
            "{a: 0, get b() { return 1; }, set b(v) {}, b: 2}",
            &["a"],
            &[ACCESSOR, ACCESSOR, NAMED],
        ),
        (
            "{b: 0, get b() { return 1; }, set b(v) {}}",
            &["b"],
            &[ACCESSOR, ACCESSOR],
        ),
        ("{a: 0, __proto__: null, b: 1}", &["a"], &[PROTO, NAMED]),
        ("{a: 0, '__proto__': null, b: 1}", &["a"], &[PROTO, NAMED]),
        ("{a: 0, ['__proto__']: null, b: 1}", &["a"], &[NAMED, NAMED]),
        ("{a: 0, __proto__() {}, b: 1}", &["a"], &[NAMED, NAMED]),
    ];
    for &(src, keys, ops) in fixed {
        cases.push((
            src.to_owned(),
            keys.iter().map(|&k| k.to_owned()).collect(),
            ops.to_vec(),
        ));
    }
    for (src, keys, ops) in &cases {
        assert_eq!(object_literal(src), (keys.clone(), ops.clone()), "{src}");
        if src == "{}" {
            continue;
        }
        // In an array the same keys end the constant form of the literal (`boilerplate_value`):
        // code then makes the element, as for the literal alone.
        assert_eq!(
            object_literal(&format!("[{src}]")),
            (keys.clone(), ops.clone()),
            "[{src}]"
        );
    }
    // A shorthand `__proto__` is an own property, and a value that is not a constant leaves a
    // place in the boilerplate (the key counts as seen).
    assert_eq!(
        object_literal("{a: 0, __proto__, b: 1}"),
        (vec!["a".to_owned()], vec![NAMED, NAMED])
    );
    assert_eq!(
        object_literal("{a: x, b: 1, a: 2}"),
        (vec!["a".to_owned(), "b".to_owned()], vec![NAMED, NAMED])
    );
}

/// Two `__proto__: v` in one literal are an early error (B.3.1), however many keys are between
/// them. A shorthand, a method or a computed key does not count.
#[test]
fn two_proto_setters_are_an_early_error() {
    let between: String = (0..100).map(|i| format!("a{i}: {i}, ")).collect();
    for keys in ["", between.as_str()] {
        let twice = format!("({{__proto__: null, {keys}'__proto__': null}});");
        match compile_case(Sloppy, &twice) {
            Err(CodegenError::Compile(e)) => assert!(e.as_syntax().is_some(), "{e}"),
            other => panic!("no early error: {other:?}"),
        }
        let once = format!(
            "var __proto__; ({{__proto__: null, {keys}__proto__, ['__proto__']: 1, __proto__() {{}}}});"
        );
        compile_case(Sloppy, &once).unwrap_or_else(|e| panic!("{once}: {e:?}"));
    }
}

/// A literal with 100,000 keys compiles, and its boilerplate has them in source order. The
/// time limit only finds a hang; it is not a speed test.
#[test]
fn literal_with_100k_keys() {
    const N: usize = 100_000;
    let start = std::time::Instant::now();
    let list: Vec<String> = (0..N).map(|i| format!("k{i}: {i}")).collect();
    let (keys, rest) = object_literal(&format!("{{{}}}", list.join(",\n")));
    assert_eq!(keys.len(), N);
    for (i, k) in keys.iter().enumerate() {
        assert_eq!(k.strip_prefix('k'), Some(i.to_string().as_str()));
    }
    assert!(rest.is_empty());
    let took = start.elapsed();
    assert!(took.as_secs() < 120, "100,000 keys took {took:?}");
}

// ---- Module records: requests and re-exports by name (module.rs) ----

fn module_records(src: &str) -> ep9_bytecode::ModuleRecords<String> {
    let unit = compile_module(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let unit = unit.unit();
    unit.module_records
        .clone()
        .expect("a module unit")
        .map_strings(|s| String::from_utf16_lossy(&unit.string(s).to_utf16()))
}

/// One ModuleRequest Record per module, in the order of the first statement that names it, and
/// each later statement finds its index.
#[test]
fn module_requests_of_many_modules() {
    const N: usize = 1_000;
    let mut src = String::new();
    for i in 0..N {
        writeln!(src, "import i{i} from './m{i}.mjs';").unwrap();
    }
    for i in (0..N).rev() {
        writeln!(src, "export {{x as e{i}}} from './m{i}.mjs';").unwrap();
        writeln!(src, "export * from './m{i}.mjs';").unwrap();
    }
    let r = module_records(&src);
    let requests: Vec<&str> = r
        .requested_modules
        .iter()
        .map(|m| m.specifier.as_str())
        .collect();
    let expected: Vec<String> = (0..N).map(|i| format!("./m{i}.mjs")).collect();
    assert_eq!(requests, expected);
    assert!(r.requested_modules.iter().all(|m| m.attributes.is_empty()));
    let imports: Vec<u32> = r.import_entries.iter().map(|e| e.module_request).collect();
    assert_eq!(imports, (0..N as u32).collect::<Vec<_>>());
    let down: Vec<u32> = (0..N as u32).rev().collect();
    assert_eq!(r.star_export_entries, down);
    let indirect: Vec<u32> = r
        .indirect_export_entries
        .iter()
        .map(|e| e.module_request)
        .collect();
    assert_eq!(indirect, down);
}

/// ModuleRequestsEqual (§16.2.1.3.1) compares the specifier and the attributes; the order of
/// the attributes in the source does not count.
#[test]
fn module_requests_with_attributes() {
    let r = module_records(
        "import a from 'm' with { type: 'json' }; \
         import b from 'm'; \
         import c from 'm' with { type: 'css' }; \
         import d from 'm' with { 'type': 'json' }; \
         export * from 'm' with { x: '1', y: '2' }; \
         import e from 'm' with { y: '2', x: '1' }; \
         import f from 'm' with { y: '1', x: '2' }; \
         import g from 'm' with {}; \
         import h from 'n' with { type: 'json' };",
    );
    let requests: Vec<String> = r
        .requested_modules
        .iter()
        .map(|m| {
            let list: Vec<String> = m
                .attributes
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            format!("{} {}", m.specifier, list.join(","))
        })
        .collect();
    assert_eq!(
        requests,
        [
            "m type=json",
            "m ",
            "m type=css",
            "m x=1,y=2",
            "m x=2,y=1",
            "n type=json"
        ]
    );
    let imports: Vec<(&str, u32)> = r
        .import_entries
        .iter()
        .map(|e| (e.local_name.as_str(), e.module_request))
        .collect();
    assert_eq!(
        imports,
        [
            ("a", 0),
            ("b", 1),
            ("c", 2),
            ("d", 0),
            ("e", 3),
            ("f", 4),
            ("g", 1),
            ("h", 5)
        ]
    );
    assert_eq!(r.star_export_entries, [3]);
}

/// ParseModule step 10.a.ii: an export of an imported name is an indirect entry with the
/// module and the name of its import; an export of a namespace object or of a local binding is
/// a local entry.
#[test]
fn module_requests_of_exported_imports() {
    use ep9_bytecode::ExportImportName as E;
    let r = module_records(
        "export { l, l as l2, d, ns, v, s as default }; \
         import d, { n as l, 'a b' as s } from 'm'; \
         import * as ns from 'n'; \
         import other, { n as l3 } from 'o'; \
         export { l3, other }; \
         export { default as q } from 'm'; \
         export * as all from 'p'; \
         var v;",
    );
    let name = |n: &str| E::Name(n.to_owned());
    let indirect: Vec<(&str, u32, E<String>)> = r
        .indirect_export_entries
        .iter()
        .map(|e| {
            (
                e.export_name.as_str(),
                e.module_request,
                e.import_name.clone(),
            )
        })
        .collect();
    assert_eq!(
        indirect,
        [
            ("l", 0, name("n")),
            ("l2", 0, name("n")),
            ("d", 0, name("default")),
            ("default", 0, name("a b")),
            ("l3", 2, name("n")),
            ("other", 2, name("default")),
            ("q", 0, name("default")),
            ("all", 3, E::All),
        ]
    );
    let local: Vec<(&str, &str)> = r
        .local_export_entries
        .iter()
        .map(|e| (e.export_name.as_str(), e.local_name.as_str()))
        .collect();
    assert_eq!(local, [("ns", "ns"), ("v", "v")]);
    // The local entry of a namespace object names the cell of its import.
    let import = r.import_entries.iter().find(|e| e.local_name == "ns");
    assert_eq!(
        r.local_export_entries[0].cell,
        import.expect("ns is imported").cell
    );
}

// ---- The declarations of sloppy eval code (`declare_eval_bindings`) ----

/// The `DeclareEval*` calls of function 0 of the eval code `src`, in code order: `fn name/P`
/// (P parameters), `var name`, `annex name`; and its `StoreEvalAnnexBFunction` calls: `store
/// name`, one per block function. Each store must read the flag register of the
/// `DeclareEvalAnnexBFunction` of the same name.
fn eval_declarations(src: &str, ctx: &ep9_bytecode::EvalContext) -> Vec<String> {
    let unit = crate::compile_eval(src, ctx, super::CompileOptions::default())
        .unwrap_or_else(|e| panic!("{src}: {e:?}"));
    let text = ep9_bytecode::disassemble(unit.unit());
    let text = text.split("\nfunction f1 ").next().expect("function 0");
    let lines: Vec<&str> = text.lines().collect();
    // The register of `op` (`op` or `op.Wide`) in line `i`.
    let register = |i: usize, op: &str| {
        let mut words = lines[i].split_whitespace();
        let found = words.any(|w| w.split('.').next() == Some(op));
        assert!(found, "no {op} in line {i}: {text}");
        words.next().expect("a register")
    };
    let (mut name, mut params, mut flag) = ("", 0, "");
    let mut flags = std::collections::HashMap::new();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some((_, f)) = l.split_once("= Function f") {
            let f: usize = f.split(' ').next().unwrap().parse().unwrap();
            params = unit.unit().functions[f].parameter_count;
        } else if l.contains("LdaConstant")
            && let Some((_, s)) = l.split_once("= String ")
        {
            name = s.split('"').nth(1).unwrap();
        } else if l.contains("JumpIfFalse") {
            flag = register(i - 1, "Ldar");
        } else if l.contains("DeclareEvalFunction,") {
            out.push(format!("fn {name}/{params}"));
        } else if l.contains("DeclareEvalVar,") {
            out.push(format!("var {name}"));
        } else if l.contains("DeclareEvalAnnexBFunction,") {
            assert!(
                flags.insert(name, register(i + 1, "Star")).is_none(),
                "{name} twice: {text}"
            );
            out.push(format!("annex {name}"));
        } else if l.contains("StoreEvalAnnexBFunction,") {
            assert_eq!(flags.get(name), Some(&flag), "{name}: {text}");
            out.push(format!("store {name}"));
        }
    }
    out
}

/// EvalDeclarationInstantiation (§19.2.1.3) in V8's order (eval.rs E7-ORDER): the functions
/// (the last one of each name, in source order of those), the `var` names, then the Annex B
/// names. Each name once. Then each block function stores to its Annex B name where it runs.
#[test]
fn eval_declarations_in_order() {
    let direct = ep9_bytecode::EvalContext {
        direct: true,
        in_function: true,
        ..ep9_bytecode::EvalContext::default()
    };
    let cases: &[(&str, &[&str])] = &[
        ("1;", &[]),
        ("var a; var b, a; var c = 1;", &["var a", "var b", "var c"]),
        (
            "function a() {} function b() {} function a(p) {} function c() {} function b(p, q) {}",
            &["fn a/1", "fn c/0", "fn b/2"],
        ),
        (
            "var a; function a() {} var b; var a; function b(p) {} var c;",
            &["fn a/0", "fn b/1", "var c"],
        ),
        (
            "var aa1; { function bb1() {} } function cc1() {}",
            &["fn cc1/0", "var aa1", "annex bb1", "store bb1"],
        ),
        (
            "{ function f() {} } { function f(p) {} } { function g() {} }",
            &["annex f", "annex g", "store f", "store f", "store g"],
        ),
        // A `var` of the eval code with the name of a block function keeps its own call.
        (
            "var v; { function w() {} } var f; { function f() {} } { function f() {} }",
            &[
                "var v", "var f", "annex w", "annex f", "store w", "store f", "store f",
            ],
        ),
        (
            "{ function f() {} } var f; function g() {} { function g() {} }",
            &[
                "fn g/0", "var f", "annex f", "annex g", "store f", "store g",
            ],
        ),
        // The binding of `c` is older than those of `b` and `a`.
        (
            "{ function b() {} } var c; { function c() {} } { function a() {} } { function b() {} }",
            &[
                "var c", "annex b", "annex c", "annex a", "store b", "store c", "store a",
                "store b",
            ],
        ),
        // A `let` of the same name stops Annex B; so does a block function in strict code.
        ("let f; { function f() {} } var v;", &["var v"]),
        (
            "switch (1) { case 1: function s() {} default: function t() {} } if (1) function u() {}",
            &[
                "annex s", "annex t", "annex u", "store s", "store t", "store u",
            ],
        ),
    ];
    for &(src, expected) in cases {
        for ctx in [&direct, &ep9_bytecode::EvalContext::default()] {
            assert_eq!(eval_declarations(src, ctx), expected, "{src}");
        }
    }
}

/// The same with 300 names, each declared twice.
#[test]
fn eval_declarations_of_many_names() {
    const N: usize = 300;
    let ctx = ep9_bytecode::EvalContext::default();
    let twice = |f: &dyn Fn(usize) -> String| -> String { (0..2 * N).map(|i| f(i % N)).collect() };
    let names = |kind: &str, tail: &str| -> Vec<String> {
        (0..N).map(|i| format!("{kind} n{i}{tail}")).collect()
    };
    assert_eq!(
        eval_declarations(&twice(&|i| format!("function n{i}() {{}}\n")), &ctx),
        names("fn", "/0")
    );
    assert_eq!(
        eval_declarations(&twice(&|i| format!("var n{i};\n")), &ctx),
        names("var", "")
    );
    let stores = names("store", "");
    assert_eq!(
        eval_declarations(&twice(&|i| format!("{{ function n{i}() {{}} }}\n")), &ctx),
        [names("annex", ""), stores.clone(), stores].concat()
    );
    // One block function per name, then a `var` of each name in the other order: the Annex B
    // names are in the order of the block functions, the bindings in the order of the `var` names.
    let blocks: String = (0..N)
        .map(|i| format!("{{ function n{i}() {{}} }}\n"))
        .collect();
    let vars: String = (0..N).rev().map(|i| format!("var n{i};\n")).collect();
    let mut down = names("var", "");
    down.reverse();
    assert_eq!(
        eval_declarations(&format!("{blocks}{vars}"), &ctx),
        [down, names("annex", ""), names("store", "")].concat()
    );
}

/// The unit of a script or a module has the text object of the front end, not a second copy.
#[test]
fn a_unit_shares_the_text_of_its_front_end() {
    for mode in [Sloppy, Module] {
        for embed_source in [true, false] {
            let made = crate::with_front_end("let a = 1;", mode.opts(), move |fe| {
                let analysis = crate::scope::analyze(fe)?;
                let options = CompileOptions {
                    embed_source,
                    ..CompileOptions::default()
                };
                let unit = super::generate(fe, &analysis, options);
                Ok((std::sync::Arc::clone(fe.source), unit))
            });
            let (text, unit) = made.expect("valid");
            let unit = unit.expect("a unit");
            let shared = unit
                .source
                .as_ref()
                .map(|s| std::sync::Arc::ptr_eq(s, &text));
            assert_eq!(shared, embed_source.then_some(true));
        }
    }
}

/// `import defer * as x` and `import source x`: `compile` refuses them, [`crate::compile_with_phases`] reads
/// them as plain imports.
#[test]
fn import_phases_name_the_feature() {
    for (src, feature) in [
        ("import defer * as x from 'y';", "import defer"),
        ("export let a;\nimport source x from 'y';", "import source"),
    ] {
        match compile_module(src) {
            Err(CodegenError::Unsupported(u)) => assert_eq!(u.feature, feature, "{src}"),
            other => panic!("{src}: {other:?}"),
        }
        let options = CompileOptions::default();
        let plain = crate::compile_with_phases(src, SourceOpts::module(), options);
        assert!(plain.is_ok(), "{src}");
    }
    // Plain names.
    for src in [
        "import defer from 'y';",
        "import source from 'y';",
        "import defer, * as x from 'y';",
        "import { defer, source } from 'y';",
    ] {
        compile_module(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}
