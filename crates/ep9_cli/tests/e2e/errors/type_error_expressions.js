// node: 24.22.1
// stress-every: 997
// The expression that a TypeError names: a call, a construct, a spread, a loop, a pattern.
// Rows left out: V8 names another part of the expression there, and that name says less.
var leave = [
  'forof | (a, b) |',
  'destr | (a && b) |',
  'forof | ({ a, b }) |',
  'forof | ({ m() {} }) |',
  'forof | ({ [a]: 1 }) |',
  'forof | (a.b, a.c) |',
  'forof | (0, a.b) |',
  'forof | (a ? 1 : 2) |',
  'call | eval("1") |',
  'raw | eval("1") |',
  'forof | (f(), a) |',
  'forof | (!a.b) |',
];
var show = (line) => { if (!leave.some((k) => line.startsWith(k))) print(line); };
var ex = ['a', 'a.b', 'a.b.c', 'a[b]', 'a["b"]', 'a["b c"]', 'a[0]', 'a[-1]', 'a[b.c]', 'a[b]["c"][1]', '(a, b)', '(a || b)', '(a && b)', '(a ?? b)', '(a + b)', '(a + b + 1)', '(a + b - 1)', '(a < b)', '(a === b)', '(a in b)', '(a instanceof Object)', '(!a)', '(typeof a)', '(void 0)', '(-a)', '(~a)', '(delete a.b)', '(a.n++)', '(++a.n)', '(a = b)', '(a.x = b)', '(a += b)', '(a.x += 1)', '(a.x ||= b)', '(a ? b : a)', '(a.q ? b.c : d.e)', '1', '1.50', '0x10', '1e21', '"str"', "'q\"q'", '`t`', '`t${a}u${b.c}`', 'true', 'null', 'undefined', '10n', '/x/gi', '[]', '[1, 2]', '[a, , b]', '[...z]', '[, 1]', '({})', '({ a: 1 })', '({ a, b })', '({ a: b.c, d: 1 })', '({ m() {} })', '({ get x() { return 1; } })', '({ ...a })', '({ [a]: 1 })', '(function () {})', '(function named() {})', '(() => {})', '(() => 1)', '(() => a.b)', '(function () { return a; })', '(async () => {})', '(class {})', '(class Q {})', '(class extends Object {})', 'f()', 'f().x', 'f()()', 'f(a, b)', 'f.g()', 'a.f().g', 'f(1)(2)(3)', 'f`x`', 'f`x${a}`', 'a.f`x`.y', 'new F', 'new F()', 'new F().x', 'new F(a).x.y', 'new a.F().x', '(new F)', 'this', 'this.x', 'this[a]', 'this.x.y', 'a?.b', 'a?.b.c', 'a?.[b]', 'a.b?.c', 'a?.b?.c', 'a.f?.()', 'a.f?.().x', '(a?.b).c', 'new.target', 'Math.PI', 'Math.max(1).x', 'globalThis.zz', 'a.b.c.d', '((a))', '((a.b))', '(a.b, a.c)', '(0, a.b)', '(1, 2, a)', '(a ? 1 : 2)', '[1, 2].x', '"s".x', '"s"[0]', '(5).x', '5..x', '(a || {}).x', '(a.q || {}).x', '({}).x', '[].x', '[][0]', '/x/.y', '(() => {}).x', '(function () {}).x', '(a = {}).x', '`x`.y', 'a.b[c.d].e', 'a[`k`]', 'a[1n]', 'a[true]', 'a[null]', 'a[undefined]', 'a[""]', 'a["0"]', 'a["1x"]', 'a["été"]', 'été', '$x_1', 'JSON.parse("1")', 'eval("1")', '(f(), a)', 'Object.assign({}, a).zz', 'a.f(a.b).c', 'a.f(() => {}).c', '(a * b % 2)', '(a ** 2)', '(a >>> 1)', '(a != b)', '(a !== b)', '(a >= b)', '[a.b]', '[[1]]', '[{ a: 1 }]', '({ a: [1] })', '({ a: { b: 1 } })', '-a.b', 'await_', 'a.class', 'a.default', 'a.b.constructor.zz', '(a, b).c', '(!a.b)', '(!!a)', '(typeof a.b)', '(a.b == null)', 'arguments', 'arguments[0]', 'arguments.length'];
var tr = (x) => { if (x[0] === '-') return '(' + x + ')'; return x; };
var F = function () { this.q = 1; };
for (const e of ex) for (const [n, form] of [['call', '(E)()'], ['raw', 'E()'], ['new', 'new (E)()'], ['spread', '[...(E)]'], ['forof', 'for (var qq of E);'], ['destr', 'const { p1 } = (E) && void 0;'], ['destr2', '({ p1: a.zz } = E);']]) { if (n === 'raw' && /^(\(?function|function|\(\) =>|\{)/.test(e)) continue; let r; try { new Function('a', 'b', 'f', 'z', 'c', 'd', 'été', '$x_1', 'await_', form.replace('E', () => tr(e))).call({ x: null }, { b: null, c: undefined, n: 1, f: () => null, q: 0 }, null, () => null, [], { d: 1 }, { e: 1 }, null, null, null); r = 'ok'; } catch (x) { r = x.name + ': ' + x.message; } if (r !== 'ok') show(n + ' | ' + e + ' | ' + r); }
