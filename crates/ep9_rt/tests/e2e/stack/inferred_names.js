// The names that V8 infers for functions without one: `M()` is called in each of them. Each case is the body of a
// function of its own; a line that starts with a space goes on with the case above it.
const M = () => {
  throw new Error('M');
};
const cases = String.raw`
const a = (1, function () { M(); }); return a;
const a = (n || function () { M(); }); return a;
const a = n || (function () { M(); }); return a;
const a = n || (() => { M(); }); return a;
const a = t ? (function () { M(); }) : 0; return a;
let a; a = n || (function () { M(); }); return a;
let a; a = (1, function () { M(); }); return a;
let a; a ||= (1, function () { M(); }); return a;
let a; a ||= n || (function () { M(); }); return a;
let a; a = (n || function () { M(); }); return a;
o.a = n || (function () { M(); }); return o.a;
o.a = (n || function () { M(); }); const g = o.a; return g;
o.a = (function () { M(); }); const g = o.a; return g;
o.a = (() => { M(); }); const g = o.a; return g;
o.a = t ? (() => { M(); }) : 0; const g = o.a; return g;
o.a = n || function () { M(); }; const g = o.a; return g;
const a = [(function () { M(); })]; return a[0];
const a = [function () { M(); }]; return a[0];
const a = [function () { M(); }]; const g = a[0]; return g;
const a = [() => { M(); }, () => { M(); }]; const g = a[1]; return g;
const a = [1, 'x[', () => { M(); }]; const g = a[2]; return g;
const a = [1, foo(2), n || function () { M(); }]; const g = a[2]; return g; function foo() {}
const a = [[1, 2], [3, () => { M(); }]]; const g = a[1][1]; return g;
o.list = [1, () => { M(); }]; const g = o.list[1]; return g;
const a = { k: n || function () { M(); } }; const g = a.k; return g;
const a = { b: 1, k: t ? () => { M(); } : null }; const g = a.k; return g;
const a = { b: 1, 'k-1': t ? () => { M(); } : null }; const g = a['k-1']; return g;
const a = { b: { c: 1 }, k: { d: [t && (() => { M(); })] } }; const g = a.k.d[0]; return g;
const a = { b: { c: 1 }, k: { d: [t && function () { M(); }] } }; const g = a.k.d[0]; return g;
const a = { ['x' + 1]: t && function () { M(); } }; const g = a.x1; return g;
const a = { 5: t && function () { M(); } }; const g = a[5]; return g;
const a = { k: [() => { M(); }] }; const g = a.k[0]; return g;
return { k: n || function () { M(); } }.k;
const z = { k: n || function () { M(); } }.k; return z;
const id = (x) => x; const z = id({ k: n || function () { M(); } }); const g = z.k; return g;
const id = (x) => x; const z = id({ k: n || function () { M(); } }, 1); const g = z.k; return g;
const id = (a, x) => x; const z = id(1, { k: n || function () { M(); } }); const g = z.k; return g;
const id = (x) => x; const z = o.id2 = id; const y = o.id2({ k: n || function () { M(); } }); const g = y.k; return g;
const id = (x) => x; id({ k: n || function () { M(); } }); return id({ k: n || function () { M(); } }).k;
const id = (x) => x; const z = id(function () { M(); }); return z;
const id = (x) => x; const z = id(n || function () { M(); }); return z;
const id = (x, y) => x; const z = id(function () { M(); }, 1); return z;
const id = (x, y) => x; const z = id(function () { M(); }, function () {}); return z;
const id = (x, y) => y; const z = id(1, function () { M(); }); return z;
const id = (x) => x; const z = [id(function () { M(); })]; return z[0];
const [a] = [function () { M(); }]; return a;
const [a] = [n || function () { M(); }]; return a;
const { a } = { a: n || function () { M(); } }; return a;
let q; ({ q } = { q: n || function () { M(); } }); return q;
let q; [q] = [1 && function () { M(); }]; return q;
o['a b'] = n || function () { M(); }; const g = o['a b']; return g;
o[1] = n || function () { M(); }; const g = o[1]; return g;
o[t + 1] = n || function () { M(); }; const g = o[2]; return g;
o[Symbol.iterator] = n || function () { M(); }; const g = o[Symbol.iterator]; return g;
const s = Symbol('q'); o[s] = function () { M(); }; const g = o[s]; return g;
o[Symbol()] = function () { M(); }; const g = o[Object.getOwnPropertySymbols(o).pop()]; return g;
o.x = o.y = o.z = n || function () { M(); }; const g = o.x; return g;
let a, b, c; a = b = c = n || function () { M(); }; return a;
let a; o.k = a = n || function () { M(); }; return a;
let a; a = o.k = n || function () { M(); }; return a;
var a = n ? 1 : t ? function () { M(); } : 2; return a;
var a = n ? 1 : n ? 2 : function () { M(); }; return a;
var a = n ? (1, 2) : function () { M(); }; return a;
var a = n ? { x: 1 } : function () { M(); }; return a;
var a = n == null ? function () { M(); } : 3; return a;
var a = n !== null ? 3 : function () { M(); }; return a;
var a = 1 >= 0 ? function () { M(); } : 3; return a;
var a = typeof n == 'x=y' ? 1 : function () { M(); }; return a;
var a = (x) => x || function () { M(); }; return a();
var a = (x) => ({ k: x || function () { M(); } }); return a().k;
var a = (x) => { return x || function () { M(); }; }; return a();
var a = function (x) { return x || function () { M(); }; }; return a();
var a = ((x) => x || function () { M(); })(); return a;
var a = (function () { return function () { M(); }; })(); return a;
var a = new Map([['k', () => { M(); }]]); return a.get('k');
var a = new Map([['k', { z: t && function () { M(); } }]]); const g = a.get('k').z; return g;
var a = 5
 return n || function () { M(); };
var a = n?.x ?? function () { M(); }; return a;
var a = n ?. x || function () { M(); }; return a;
var a = t && !n && function () { M(); }; return a;
var a = +t && -t && function () { M(); }; return a;
var a = t + 1 && function () { M(); }; return a;
class C { static s = n || function () { M(); }; f = n || function () { M(); }; } const g = C.s; return g;
class C { static s = n || function () { M(); }; f = n || function () { M(); }; } const g = new C().f; return g;
class C { static s = [() => { M(); }]; } const g = C.s[0]; return g;
class C { #p = n || function () { M(); }; g() { return this.#p; } } const g = new C().g(); return g;
function K() { this.m = function () { M(); }; } const g = new K().m; return g;
function K() { this.m = n || function () { M(); }; } const g = new K().m; return g;
function k() { this.m = n || function () { M(); }; } const g = new k().m; return g;
function K() { this.a = { b: n || function () { M(); } }; } const g = new K().a.b; return g;
function K() {} K.prototype.m = n || function () { M(); }; const g = new K().m; return g;
function K() {} K.prototype = { m: n || function () { M(); } }; const g = new K().m; return g;
function K() {} K.prototype['m'] = function () { M(); }; const g = new K().m; return g;
function K() {} K.prototype[Symbol.iterator] = function () { M(); }; const g = new K()[Symbol.iterator]; return g;
exports.e = void 0; exports.e = (0, function () { M(); }); const g = exports.e; return g;
o.f = () => o; o.f().z = function () { M(); }; const g = o.z; return g;
o.f = () => o; o.f(1).z = n || function () { M(); }; const g = o.z; return g;
(n || o).w = function () { M(); }; const g = o.w; return g;
this.self = function () { M(); }; const g = this.self; return g;
globalThis.gg = n || function () { M(); }; const g = globalThis.gg; return g;
let a = n; if (!a) a = t && function () { M(); }; return a;
for (var a = n || function () { M(); }, i = 0; i < 1; i++); return a;
for (const a of [function () { M(); }]) return a;
const a = \u0061bc() || function () { M(); }; function abc() {} return a;
const h = (z, p = n || function () { M(); }) => p; return h();
switch (1) { case 1: return n || function () { M(); }; }
lbl: { const a = n || function () { M(); }; return a; }
const ab = { m() { return n || function () { M(); }; } }; return ab.m();
const ab = { get m() { return function () { M(); }; } }; return ab.m;
var a = n /* = */ || /* x = */ function () { M(); }; return a;
var a = // = b
  n || // c =
  function () { M(); }; return a;
o.deep = { a: { b: { c: function () { return n || function () { M(); }; } } } }; return o.deep.a.b.c();
o.deep = { a: { b: { c: t && function () { M(); } } } }; const g = o.deep.a.b.c; return g;
o.cls = class { m() { M(); } }; const g = new o.cls(); return () => g.m();
const cl = n || class { m() { M(); } }; const g = new cl(); return () => g.m();
const cl = [class { m() { M(); } }]; const g = new cl[0](); return () => g.m();
o.cls = class { constructor() { M(); } }; return () => new o.cls();
const cl = (0, class { constructor() { M(); } }); return () => new cl();
function K() { const a = n || function () { M(); }; return a; } return K();
function K() { const a = [n || function () { M(); }]; return a[0]; } return K();
function K() { return { k: n || function () { M(); } }; } const g = K().k; return g;
function K() { o.z = function () { M(); }; } K(); const g = o.z; return g;
class K { constructor() { this.m = function () { M(); }; } } const g = new K().m; return g;
class K { constructor(a) { this.m = a || function () { M(); }; } } const g = new K().m; return g;
class K { M2() { this.m = function () { M(); }; } } const k = new K(); k.M2(); const g = k.m; return g;
const K = () => { o.z = function () { M(); }; }; K(); const g = o.z; return g;
const K = () => { const z = n || function () { M(); }; return z; }; const g = K(); return g;
const K = function () { o.z = function () { M(); }; }; K(); const g = o.z; return g;
const K = async function () { o.z = function () { M(); }; }; K(); const g = o.z; return g;
o.K = function () { o.z = function () { M(); }; }; o.K(); const g = o.z; return g;
o.K = function () { this.z = function () { M(); }; }; o.K(); const g = o.z; return g;
function K() { function in1() { this.z = function () { M(); }; } in1.call(o); } K(); const g = o.z; return g;
function K() { [1].forEach(function () { o.z = function () { M(); }; }); } K(); const g = o.z; return g;
function K() { [1].forEach(() => { o.z = function () { M(); }; }); } K(); const g = o.z; return g;
(function K() { o.z = function () { M(); }; })(); const g = o.z; return g;
function _K() { o.z = function () { M(); }; } _K(); const g = o.z; return g;
function $K() { o.z = function () { M(); }; } $K(); const g = o.z; return g;
function É() { o.z = function () { M(); }; } É(); const g = o.z; return g;
function K() { class Q { m() { M(); } } return new Q(); } const g = K(); return () => g.m();
function K() { o.Q = class { m() { M(); } }; return new o.Q(); } const g = K(); return () => g.m();
function K() { const a = function () { M(); }; return a; } return K();
function K() { return function () { M(); }; } return K();
function K() { return n || function () { M(); }; } return K();
function K() { return [function () { M(); }]; } return K()[0];
function K() { setTimeout2(function () { M(); }); } let q; function setTimeout2(f) { q = f; } K(); return q;
function K() { var self = this; self.on = function () { M(); }; } const g = new K().on; return g;
function K() { this.a = this.b = function () { M(); }; } const g = new K().b; return g;
function K() { this['a'] = function () { M(); }; } const g = new K().a; return g;
function K() { this.x.y = function () { M(); }; } K.prototype.x = {}; const g = new K().x.y; return g;
function K() { let p = { get a() { return n || function () { M(); }; } }; return p.a; } return K();
class K { static { this.z = function () { M(); }; } } const g = K.z; return g;
class K { static { o.z = function () { M(); }; } } const g = o.z; return g;
class K { z = { b: n || function () { M(); } }; } const g = new K().z.b; return g;
f1().z = function () { M(); }; function f1() { return o; } const g = o.z; return g;
new (class { constructor() { return o; } })().z = function () { M(); }; const g = o.z; return g;
var a = (function () { M(); }); return a;
o.a = (((n || function () { M(); }))); const g = o.a; return g;
o.a = ((function () { M(); })); const g = o.a; return g;
o.a = (n, (function () { M(); })); const g = o.a; return g;
o.a = (n || function () { M(); }).bind(null); const g = o.a; return g;
const a = { b(z = n || function () { M(); }) { return z; } }; return a.b();
let x1 = 1, a = n || function () { M(); }; return a;
let x1 = 1,
  a = n || function () { M(); }; return a;
foo(o.a = n || function () { M(); }); function foo() {} const g = o.a; return g;
foo(1, o.a = n || function () { M(); }); function foo() {} const g = o.a; return g;
const a = t + { k: n || function () { M(); } }; return 1;
const a = Object.assign({}, { k: n || function () { M(); } }); const g = a.k; return g;
const a = foo({ k: { q: n || function () { M(); } } }); function foo(x) { return x; } const g = a.k.q; return g;
const a = foo({ k: { q: [1, () => { M(); }] } }); function foo(x) { return x; } const g = a.k.q[1]; return g;
const a = foo({ k: [{ q: t ? () => { M(); } : 0 }] }); function foo(x) { return x; } const g = a.k[0].q; return g;
const a = foo([() => { M(); }]); function foo(x) { return x; } const g = a[0]; return g;
o.foo = (x) => x; const a = o.foo([() => { M(); }]); const g = a[0]; return g;
o.foo = (x) => x; const a = o.foo([{ q: n || function () { M(); } }]); const g = a[0].q; return g;
return [() => { M(); }][0];
for (const g of [1, () => { M(); }]) if (g !== 1) return g;
for (const [, g] of [['a', () => { M(); }]]) return g;
// it's a note = here
 const a = n || function () { M(); }; return a;
o.a = 1; // x = y
 return (function () { M(); });
o.b = // the value
 n || function () { M(); }; const g = o.b; return g;
o.b = /* c = */ n || /* d */ function () { M(); }; const g = o.b; return g;
const a = {
  // one: 1,
  k: n || function () { M(); }, // two
  l: 2 }; const g = a.k; return g;
const a = [ // the = list
  function () { M(); }]; const g = a[0]; return g;
const u = 'http://x'; o.c = n || function () { M(); }; const g = o.c; return g;
o.a = 1 // no semicolon
 const g = [function () { M(); }]; return g[0];
o.a = (n || function () { M(); }).bind(null); const g = o.a; return g;
o.a = (n || function () { M(); }) .bind; const g = () => { throw new Error('q'); }; return g;
const a = [function () { M(); }].map((x) => x); const g = a[0]; return g;
const a = [1, function () { M(); }].slice(1); const g = a[0]; return g;
const a = [function () { M(); }, 1].slice(0); const g = a[0]; return g;
const a = [function () { M(); }, function () { }].slice(0); const g = a[0]; return g;
const a = [n || function () { M(); } ].concat([]).slice(0); const g = a[0]; return g;
const a = { k: n || function () { M(); } }.k.bind(null); const g = a; return g;
const a = Object.freeze([function () { M(); }]).slice(0); const g = a[0]; return g;
const a = [n || function () { M(); }].length ? function () { M(); } : 0; const g = a; return g;
const a = [[n || function () { M(); }]].flat(); const g = a[0]; return g;
const a = [{ k: n || function () { M(); } }].slice(0); const g = a[0].k; return g;
const id = (x) => x; const a = [id(n || function () { M(); })].slice(0); const g = a[0]; return g;
const a = (n || function () { return function () { M(); }; })(); const g = a; return g;
let q; const a = n || (async () => { try { M(); } catch (e) { q = e; } }); return () => { a(); throw q; };
let q; const a = n || (async function () { try { M(); } catch (e) { q = e; } }); return () => { a(); throw q; };
let q; const a = n || async function () { try { M(); } catch (e) { q = e; } }; return () => { a(); throw q; };
let q; const a = (async () => { try { M(); } catch (e) { q = e; } })(); return () => { throw q; };
o.a = function () { M(); }.bind(o); const g = o.a; return g;
o.a = function () { M(); } .bind (this, 1); const g = o.a; return g;
const a = { k: function () { M(); }.bind(o), l: 1 }; const g = a.k; return g;
const a = n || function () { M(); }.bind(o); return a;
const a = function (e) { return function () { M(); }; }({}); return a;
const a = function () { return () => { M(); }; }
 .call(o); return a;
let q; const a = function (e) { try { M(); } catch (e) { q = e; } return e; }({}); return () => { throw q; };
let q; exports.a = async function () { try { M(); } catch (e) { q = e; } }(); return () => { throw q; };
const a = function () { M(); }
 let b = (1); return a;
const a = [function () { M(); }.bind(o)]; const g = a[0]; return g;
const a = t ? function () { M(); } : (n); return a;
`;
const list = [];
for (const line of cases.trim().split('\n')) {
  if (line[0] === ' ') list[list.length - 1] += `\n${line}`;
  else list.push(line.replaceAll('\\`', '`'));
}
for (const source of list) {
  const o = { a: null };
  const f = new Function('n', 't', 'o', 'M', 'exports', source).call({}, null, 1, o, M, {});
  let lines;
  try {
    f();
  } catch (e) {
    lines = e.stack.split('\n    at ');
  }
  // The line below `M`: with no name it is the place alone.
  const name = /^(.*) \(eval at/.exec(lines[2]);
  print((name === null ? '-' : name[1]).padEnd(22), source.replace(/\n */g, ' | '));
}
