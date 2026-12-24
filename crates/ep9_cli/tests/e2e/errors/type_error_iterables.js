// node: 24.22.1
// stress-every: 997
// The text for a value that is not iterable, by the place and by the expression.
// Rows left out: V8 names another part of the expression there, and that name says less.
var leave = [
  'forof    | k ? 5 : 6        |',
  'forof    | (0, x)           |',
  'dflt     | f()              |',
  'dflt     | o.g()            |',
  'dflt     | new C()          |',
  'dflt     | JSON.parse("5")  |',
  'dflt     | Symbol("q")      |',
  'yields   | f()()            |',
  'yields   | 1 + 2            |',
  'yields   | -x               |',
  'objdecl  | `a${k}` && 5     |',
];
var show = (line) => { if (!leave.some((k) => line.startsWith(k))) print(line); };
var inits = ['x', 'u', 'nn', 'o.p', 'o.u', 'o[k]', 'f()', 'o.g()', 'f()()', 'new C()', 'this', '1', '"s"', 'null', 'undefined', '{}', '[1][5]', 'a || b', 'u ?? 5', 'k ? 5 : 6', '1 + 2', 'x + 1', '!x', 'typeof x === 1', '(0, x)', '() => 1', 'function () {}', 'x = 5', 'o.p = 5', '`a${k}` && 5', 'o?.p', 'o?.u', '-x', 'x++', 'o.p++', 'class {}', '/a/', '10n', 'true', 'void 0', 'JSON.parse("5")', 'Symbol("q")'];
var forms = { decl: 'const [p1] = E;', assign: 'let v; [v] = E;', spread: '[...(E)]', forof: 'for (const q of E);', arg: 'f(...(E))', arg2: 'f(1, ...(E))', arg3: 'f(...(E), 1)', dflt: '(([q] = E) => q)()', yields: '(function* () { yield* E; })().next()', nested: 'const [[p1]] = [E];', prop: 'const { r: [p1] } = { r: E };', forpat: 'for (const [p1] of [E]);', forpat2: 'let p1; for ([p1] of [E]);', forinit: 'for (let [p1] = E; ;) break;', empty: 'const [] = E;', rest: 'const [...p1] = E;', setctor: 'new Set(E)' , fnparam: '(function ([q]) {})(E)', objdecl: 'const { p1 } = (E) && null;'};
var f = () => null;
for (const n in forms) for (const e of inits) { let r; try { new Function('x', 'u', 'nn', 'o', 'k', 'f', 'C', 'a', 'b', forms[n].replace('E', () => (e[0] === '{' && n === 'forof') ? '(' + e + ')' : e)).call(7, 5, undefined, null, { p: 5, u: undefined, g: () => ({}) }, 'p', f, class CC {}, 0, null); r = 'ok'; } catch (z) { r = z.name + ': ' + z.message; } show(n.padEnd(8) + ' | ' + e.padEnd(16) + ' | ' + r); }
