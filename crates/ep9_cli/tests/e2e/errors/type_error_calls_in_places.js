// node: 24.22.1
// stress-every: 997
// The text for calls that fail inside other expressions.
// Rows left out: V8 names another part of the expression there, and that name says less.
var leave = [
  'decl     | id(id)(five)           |',
  'declvar  | id(id)(five)           |',
  'two      | id(id)(five)           |',
  'yields   | u()                    |',
  'yields   | o.nope()               |',
  'yields   | o.q.nope(1)            |',
  'yields   | o["nope"]()            |',
  'yields   | o[five]()              |',
  'yields   | f()()                  |',
  'yields   | o.f()()                |',
  'yields   | (0, u)()               |',
  'yields   | new u()                |',
  'yields   | new o.nope()           |',
  'yields   | u`x`                   |',
  'yields   | o.nope`x`              |',
  'yields   | u(...[])               |',
  'yields   | o.nope(...[])          |',
  'yields   | o.nope?.x()            |',
  'yields   | this.nope()            |',
  'yields   | id(o).nope()           |',
  'yields   | Object.keys(o).nope()  |',
  'yields   | [1].nope()             |',
  'yields   | "s".nope()             |',
  'yields   | JSON.nope()            |',
  'dfltq    | o.nope?.x()            |',
  'dfltq    | (() => 5)()            |',
  'dfltq    | (function () {})()     |',
  'dfltq    | f()                    |',
  'dfltq    | o.f()                  |',
  'dfltq    | o.f(1, 2)              |',
  'dfltq    | id(five)               |',
  'dfltq    | id(id)(five)           |',
  'objp     | o.nope?.x()            |',
  'objp     | (function () {})()     |',
  'objp     | f()                    |',
  'objp     | o.f()                  |',
  'objp     | o.f(1, 2)              |',
];
var show = (line) => { if (!leave.some((k) => line.startsWith(k))) print(line); };
var o = { q: {}, f() { return null; }, five: 5, a: { b: 7 } }, u, nn = null, five = 5; function f() { return null; } function id(x) { return x; }
var ex = ['nope()', 'u()', 'o.nope()', 'o.q.nope(1)', 'o["nope"]()', 'o[five]()', 'f()()', 'o.f()()', 'f().x()', '(0, u)()', 'new u()', 'new o.nope()', 'u`x`', 'o.nope`x`', 'u(...[])', 'o.nope(...[])', 'o.nope?.x()', 'o.q?.nope()', 'this.nope()', '(() => 5)()', '(function () {})()', 'id(o).nope()', 'await0()', 'super0', 'f()', 'o.f()', 'o.f(1, 2)', 'five', 'o.five', 'id(five)', 'id(id)(five)', 'Object.keys(o).nope()', '[1].nope()', '"s".nope()', 'JSON.nope()'];
var forms = { stmt: 'E;', spread: '[...E]', forof: 'for (const a of E);', forof2: 'for (const [a] of E);', decl: 'const [a] = E;', declvar: 'var [a, b] = E;', two: 'const z = 1, [a] = E;', assign: 'let v; [v] = E;', arg: 'id(...E)', arg3: 'id(1, ...E, 2)', newarg: 'new Object(...E)', yields: 'function* g() { yield* E; } [...g()];', map: 'new Map(E)', objd: 'const { a } = E;', nest: 'const { a: [b] } = E;', nest2: 'const [{ a }] = [E];', nest3: 'const [[a]] = [E];', nest4: 'const { five: [b] } = o;', dfltp: '(([a]) => a)(E);', dfltq: '(([a] = E) => a)();', objp: '(({ a: [b] }) => b)({ a: E });', ret: '(() => { return E; })();', paren: '(E)', plus: '1 + E', arr: '[E]', awaited: 'const x = E, y = 1;', fora: 'for (const a in E);' };
for (var n in forms) for (var e of ex) { var r = 'ok'; try { (0, eval)('(function () { ' + forms[n].replace('E', e) + ' }).call(o)'); } catch (x) { r = String(x); } show(n.padEnd(8) + ' | ' + e.padEnd(22) + ' | ' + r); }
