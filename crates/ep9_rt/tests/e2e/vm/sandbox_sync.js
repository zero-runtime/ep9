// stress-every: 35
// node:vm sandbox sync (R32 rank 1, RT-VM-FAST-CONTEXT): the forwarders read the sandbox with a
// plain [[Get]], and the entry and exit skip their walks when nothing changed. Each block runs
// a context several times, with changes to the sandbox or the global between and during runs.
// Each block is an arrow function that runs at once, so its contexts are garbage when it ends:
// under --gc-stress (a collection before every allocation) a context that stays alive is walked
// by every later allocation, and with all 17 kept to the end this file took 950 s of the 1200 s
// child limit of tests/e2e.rs in a debug build. A plain { } block is not enough: the frame of
// the file keeps their values to the end.
const vm = require('node:vm');

(() => {
// Reads and writes, many runs of one Script.
const rw = { a: 1 };
vm.createContext(rw);
const readA = new vm.Script('a');
const out = [];
for (let i = 0; i < 4; i++) {
  out.push(readA.runInContext(rw));
  vm.runInContext('a = a * 10', rw);
  out.push(rw.a);
  rw.a += 1;
}
print('reads and writes', out.join());
print('loop of reads', vm.runInContext('(function () { var s = 0; for (var i = 0; i < 200; i++) s += a; return s; })()', rw));
})();

(() => {
// A context reused after its sandbox changed: a key added, a key deleted, a value changed, a
// data key made a getter, a key added again.
const ch = { x: 1 };
vm.createContext(ch);
const probe = new vm.Script('[typeof x, typeof y, typeof x === "undefined" ? "-" : x, typeof y === "undefined" ? "-" : y].join(":")');
print('changed 0', probe.runInContext(ch));
ch.y = 2;
print('changed 1', probe.runInContext(ch));
delete ch.x;
print('changed 2', probe.runInContext(ch), Object.keys(ch).join());
ch.y = { o: 1 };
print('changed 3', vm.runInContext('y.o', ch));
let reads = 0;
Object.defineProperty(ch, 'y', { get() { reads += 1; return 40 + reads; }, enumerable: true, configurable: true });
print('changed 4', probe.runInContext(ch), probe.runInContext(ch), reads);
ch.x = 'back';
print('changed 5', probe.runInContext(ch));
})();

(() => {
// A getter on the sandbox: read once per read in the context, never by the sync.
let n = 0;
const gs = { get g() { n += 1; return n; } };
vm.createContext(gs);
const readG = new vm.Script('g + g');
const sums = [];
for (let i = 0; i < 3; i++) sums.push(readG.runInContext(gs));
vm.runInContext('0', gs);
vm.runInContext('0', gs);
print('getter', sums.join(), n);
})();

(() => {
// A deleted key: in the context and in the program.
const dk = { d: 1, e: 2 };
vm.createContext(dk);
vm.runInContext('d', dk);
vm.runInContext('delete d', dk);
print('deleted in context', 'd' in dk, vm.runInContext('typeof d', dk));
delete dk.e;
print('deleted in program', vm.runInContext('typeof e', dk), Object.keys(dk).join());
dk.e = 'e2';
print('added again', vm.runInContext('e', dk));
})();

(() => {
// Declarations: a function that replaces a sandbox key, a var that the program changes, a
// property of this.
const dc = { f: 1 };
vm.createContext(dc);
vm.runInContext('function f() { return "F"; }', dc);
print('function', typeof dc.f, vm.runInContext('f()', dc), vm.runInContext('f()', dc));
vm.runInContext('var v = 1;', dc);
dc.v = 5;
print('var from the program', vm.runInContext('v', dc), vm.runInContext('v', dc));
vm.runInContext('v = 7', dc);
print('var to the program', dc.v);
dc.v = 8;
vm.runInContext('0', dc);
print('var again', vm.runInContext('v + 1', dc), dc.v);
vm.runInContext('this.t = 1', dc);
dc.t = 2;
print('this.t', vm.runInContext('t', dc), dc.t);
vm.runInContext("Object.defineProperty(globalThis, 'f2', { value: 3, writable: true, enumerable: true, configurable: true })", dc);
print('defined', dc.f2, vm.runInContext('f2', dc));
dc.f2 = 4;
print('defined then set', vm.runInContext('f2', dc));
})();

(() => {
// A run in the same context from inside a run.
const ne = { k: 0 };
vm.createContext(ne);
ne.inner = () => vm.runInContext('k += 1; k', ne);
print('nested', vm.runInContext('inner() + inner() + k', ne), ne.k, vm.runInContext('k', ne));
})();

(() => {
// compileFunction with a parsingContext whose sandbox changed.
const cf = { q: 1 };
vm.createContext(cf);
vm.runInContext('q', cf);
cf.r = 'r';
const fq = vm.compileFunction('return [q, typeof r === "undefined" ? "-" : r].join()', [], { parsingContext: cf });
cf.q = 2;
print('compileFunction', fq());
})();

(() => {
// A Proxy sandbox.
const target = { p: 1 };
const px = new Proxy(target, {});
vm.createContext(px);
print('proxy', vm.runInContext('p', px), vm.runInContext('p = 2; p', px), target.p);
target.p2 = 3;
print('proxy added', vm.runInContext('p2', px), vm.runInContext('p2', px));
})();

(() => {
// Symbol keys and many keys.
const sym = Symbol('s');
const many = { [sym]: 'sym' };
for (let i = 0; i < 40; i++) many[`m${i}`] = i;
vm.createContext(many);
const sumMany = new vm.Script('var t = 0; for (var i = 0; i < 40; i++) t += globalThis["m" + i]; t');
print('many', sumMany.runInContext(many), sumMany.runInContext(many), many.t);
many.m20 = 1000;
print('many changed', sumMany.runInContext(many));
print('symbol', vm.runInContext('Object.getOwnPropertySymbols(globalThis).length > 0', many));
})();

(() => {
// A key that a main-realm function adds to the sandbox during a run; a function of the context
// that writes a sandbox key when the program calls it; the exit of a run that throws.
const ad = { k: 1 };
vm.createContext(ad);
ad.add = () => { ad.added = 1; };
print('added in a run', vm.runInContext('add(); typeof added', ad), vm.runInContext('added', ad));
const cw = { a: 1 };
vm.createContext(cw);
const inc = vm.runInContext('(function () { a += 1; return a; })', cw);
print('closure writes', inc(), inc(), cw.a, vm.runInContext('a', cw));
const th = {};
vm.createContext(th);
try {
  vm.runInContext('var z = 1; w = 2; throw new Error("x")', th);
} catch (e) {
  print('threw', e.message);
}
print('after throw', th.z, th.w, vm.runInContext('z + w', th));
})();

(() => {
// The accessors on the global are strict functions: a function of the context that a sandbox
// getter or setter calls during the access gets a TypeError for their `caller` and `arguments`
// (a sloppy accessor would give the main-realm function that read or wrote the key). A write
// that the sandbox refuses is dropped in sloppy code; a setter's throw and receiver are kept.
const sc = {};
vm.createContext(sc);
const peek = vm.runInContext('(function (k, w, p) { var d = Object.getOwnPropertyDescriptor(globalThis, k); var f = d && d[w]; try { return typeof f + ":" + typeof f[p]; } catch (e) { return typeof f + ":" + e.name; } })', sc);
const seen = [];
Object.defineProperty(sc, 'acc', {
  get: function () { 'use strict'; seen.push(peek('acc', 'get', 'caller'), peek('acc', 'get', 'arguments')); return 1; },
  set: function (v) { 'use strict'; seen.push(peek('acc', 'set', 'caller'), peek('acc', 'set', 'arguments')); },
  enumerable: true,
  configurable: true,
});
vm.runInContext('0', sc);
const scG = vm.runInContext('globalThis', sc);
new Function('G', 'return G.acc;')(scG);
new Function('G', 'G.acc = 2;')(scG);
print('strict accessors', seen.join());
const fr = Object.freeze({ f: 1 });
vm.createContext(fr);
const ro = {};
Object.defineProperty(ro, 'r', { value: 1, writable: false, enumerable: true, configurable: true });
vm.createContext(ro);
const go = { get g() { return 5; } };
vm.createContext(go);
print('refused writes', vm.runInContext('f = 2; f', fr), fr.f, vm.runInContext('r = 2; r', ro), ro.r, vm.runInContext('g = 2; g', go));
let recv;
const st = { get t() { return 1; }, set t(v) { recv = this; throw new Error(`no ${v}`); } };
vm.createContext(st);
try {
  vm.runInContext('t = 3', st);
} catch (e) {
  print('setter', e.message, recv === st);
}
})();
