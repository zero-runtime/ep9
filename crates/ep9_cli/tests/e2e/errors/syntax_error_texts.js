// node: 24.22.1
// stress-every: 997
// The texts of the errors of the parser.
// Rows left out: V8 has another text there.
var leave = [
  '"/(/" => ',
  '"function* g() { var yield }" => ',
  '"yield 1" => ',
  '"class { }" => ',
  '"#a" => ',
  '"class A { constructor = 1 }" => ',
  '"new.foo" => ',
  '"a() = 1" => ',
  '"a()++" => ',
  '"--a()" => ',
  '"for (f() in a);" => ',
  '"({1})" => ',
  "\"({\\\"a\\\"})\" => ",
  '"({if})" => ',
  '"({class})" => ',
  '"(a) (b) => 1" => ',
  '"(...a)" => ',
  '"(...a) + 1" => ',
  '"(a, ...b)" => ',
  '"f(1,) => 1" => ',
  '"a ?? b || c" => ',
  '"a || b ?? c" => ',
  '"1_" => ',
  '"1__0" => ',
  '"0_1" => ',
  "\"\\\\\" => ",
  '"@" => ',
  '"@a" => ',
  '"@a class A {}" => ',
  '"a: let b" => ',
  '"if (1) let a" => ',
  '"if (1) const a = 1" => ',
  '"of of" => ',
  '"let x = 1, let y = 2" => ',
  '"async () => { for await (a in b); }" => ',
  '"using a = 1" => ',
  '"x = { async a }" => ',
  '"class A { static { await } }" => ',
];
var show = (line) => { if (!leave.some((k) => line.startsWith(k))) print(line); };
var S = ['a b', 'a "s"', 'a 1', 'a `t`', 'a /x/g', '{', '(', '[', 'f(', 'f(a', 'f(a,', '[1', '[1,', '({', '({a', '({a:', '({a:1', '`a', '`a${', '`a${b', '"abc', "'abc", '"abc\n"', '/a', '/a\nb/', '/[/', '/(/', '/a/gg', '/a/x', '/*', 'var', 'var 1', 'var a b', 'var a =', 'var a = ;', 'var a = )', 'var "s"', 'var [', 'var [a', 'var {', 'var {a', 'var [a];', 'var {a};', 'let', 'let a; let a', 'let a; var a', 'var a; let a', 'const a', 'const a;', 'const a, b = 1', 'let [a];', 'let let = 1', 'let a, a', 'function f() { let a; var a; }', 'function f(a) { let a }', 'class A {} class A {}', 'let a; function a() {}', 'try {} catch (e) { let e }', 'if', 'if (', 'if (a', 'if (a)', 'if a', 'if () {}', 'else', 'if (a) else', 'for', 'for (', 'for (;;', 'for (var i', 'for (var i of', 'for (let a, b of c);', 'for (var i = 0 of c);', 'for (a of b, c);', 'for (let of of x)', 'while', 'while (', 'while ()', 'do', 'do a', 'do {} (a)', 'do {} while', 'switch', 'switch (a)', 'switch (a) { foo }', 'switch (a) { case }', 'switch (a) { default: default: }', 'try', 'try {}', 'try { } catch', 'try {} catch (', 'try {} catch () {}', 'try {} foo', 'throw', 'throw\na', 'return', 'return 1', 'break', 'continue', 'break a', 'continue a', 'while (1) { break a }', 'a: while (1) { a: ; }', 'a: { continue a }', 'function', 'function (', 'function () {}', 'function f', 'function f(', 'function f(a', 'function f(a b) {}', 'function f(1) {}', 'function f() {', 'function f(...a, b) {}', 'function f(...a = 1) {}', 'function* g() { yield = 1 }', 'function* g() { var yield }', 'async function f() { await }', 'async function f() { var await }', 'await 1', 'await x', 'function f() { await 1 }', 'function f() { await x }', 'for await (a of b);', 'yield 1', 'class', 'class A', 'class A {', 'class { }', 'class A { a b }', 'class A { constructor() {} constructor() {} }', 'class A { get constructor() {} }', 'class A { constructor() { super() } }', 'class A extends B { foo() { super() } }', 'class A { #a; #a }', 'class A { foo() { this.#b } }', 'a.#b', '#a', 'class A { #constructor }', 'class A { static prototype() {} }', 'class A { constructor = 1 }', 'class A { *constructor() {} }', 'class A { async constructor() {} }', 'class A extends {}', 'class A { x = arguments }', 'super.x', 'super()', 'super', 'new.target', 'new.foo', 'import.meta', 'import a from "b"', 'import { a } from "b"', 'import "a"', 'import', 'import(', 'import()', 'export default 1', 'export const a = 1', 'export { a }', '1 = 2', 'a() = 1', 'a + b = 1', '(a, b) = 1', '1++', '++1', 'a()++', '--a()', 'for (1 of a);', 'for (f() in a);', 'for (1 in a);', '[1] = a', '({a: 1} = b)', '({a}) = 1', '[a, ...b, c] = d', '[...a = 1] = b', '({a = 1})', '({a: 1, a = 2})', '({get a})', '({get a(b) {}})', '({set a() {}})', '({set a(b, c) {}})', '({set a(...b) {}})', '({a b})', '({1})', '({"a"})', '({if})', '({class})', '({__proto__: 1, __proto__: 2})', '({async *})', '(a, )', '()', '() ', '(a) (b) => 1', '(a, b', '(...a)', '(...a) + 1', '(a, ...b)', '(1) => 1', '(a, 1) => 1', 'a => {} ()', 'a => {} + 1', 'a => {}.x', '(a, a) => 1', 'f(1,) => 1', 'async (a, 1) => 1', 'async a b', 'a\n=> 1', '(a)\n=> 1', 'a ? b', 'a ? b :', 'a ? : c', 'a ??', 'a ?? b || c', 'a || b ?? c', 'a &&', 'a +', '+', '-', '!', 'typeof', 'delete', 'void', 'new', 'new (', 'new a?.b()', 'a?.b = 1', 'a?.b++', 'a?.`x`', 'a.', 'a.1', 'a.(', 'a..b', 'a[', 'a[]', 'a[1', '-a ** b', 'typeof a ** b', '1a', '3in []', '1_', '1__0', '0_1', '0x', '0xg', '0b2', '0b', '0o8', '1e', '1e+', '1n.5', '1.5n', '01n', '09.5n', '"\\x"', '"\\xg1"', '"\\u"', '"\\u{110000}"', '"\\u{"', '`\\x`', '`\\01`', '\\', '\\u', '\\u0031a', 'a\\u0020b', '@', '@a', '@a class A {}', '#', '#!x', '~', '%', '%a', ')', ']', '}', '};', 'a)', 'a]', 'a}', ',', ';,', ':', 'a:', 'a: let b', 'if (1) let a', 'if (1) let\na', 'while (1) function f() {}', 'if (1) class A {}', 'if (1) const a = 1', 'label: function* g() {}', 'label: class A {}', 'label: async function f() {}', 'if (a) async function f() {}', '=', '=>', '=> 1', '==', '...a', '[...]', 'f(...)', '{...a}', 'enum', 'enum A {}', 'enum = 1', 'var enum', 'var if', 'var class = 1', 'var this', 'var null = 1', 'var true', 'var new', 'if = 1', 'a.b c', 'a = 1 b', 'a\n++\n', 'debugger a', 'var a; var b c', 'with', 'with (a)', 'with a', 'in', 'a in', 'instanceof', 'of of', 'let\nlet', 'x = {a: 1 b: 2}', 'x = [1 2]', 'f(1 2)', 'x = {a: 1, b 2}', 'x = {,}', '"use strict"; with (a) {}', '"use strict"; var eval', '"use strict"; eval = 1', '"use strict"; arguments++', '"use strict"; var let', '"use strict"; let = 1', '"use strict"; var static', '"use strict"; interface', '"use strict"; var yield', '"use strict"; delete a', '"use strict"; delete (a)', '"use strict"; 010', '"use strict"; 08', '"use strict"; "\\01"', '"use strict"; "\\8"', '"use strict"; function f(a, a) {}', '"use strict"; function eval() {}', '"use strict"; if (a) function f() {}', 'function f(a, a) { "use strict" }', 'function f(a = 1) { "use strict" }', 'function eval() { "use strict" }', '(a = 1, a) => 1', 'function f(a, a = 1) {}', 'function f({a}, a) {}', '<!-- x\n1 2', 'a --> b c', 'JSON.parse(', 'console.log("a"', 'console.log("a)', 'function f() { return 1', 'x = function () { return', 'const { a, b } = c, d;', 'for (const a;;);', 'for (const a in b, c d);', 'let x = 1, let y = 2', 'async () => { await }', 'async () => { for await (a in b); }', 'function f() { "use strict"; 010 }', 'new.target = 1', 'import.meta = 1', 'a?.()= 1', 'let [a, a] = b', 'let {a, b: a} = c', 'using a = 1', 'x = { get }', 'x = { get a, b }', 'x = { async a }', 'x = { *a }', 'class A { static { await } }', 'class A { static { return } }', 'class A { static { arguments } }', 'class A { "constructor"() {} constructor() {} }', 'class A { #a() {} get #a() {} }', 'class A { #a; m() { delete this.#a } }', '`${}`', '`${a b}`', 'f`\\u`; 1 2', '({ f() { super() } })', 'function f() { super.x }', 'function f() { super() }', '(function () { new.target }); () => new.target'];
for (var s of S) { var r; try { new Function; (0, eval)((s[0] === '"' ? '' : 'if (0) { }\n') + s); r = 'ok'; } catch (e) { r = e instanceof SyntaxError ? e.message : 'runtime'; } show(JSON.stringify(s) + ' => ' + r); }
