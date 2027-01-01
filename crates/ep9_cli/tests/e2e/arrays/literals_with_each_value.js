// stress-every: 250
// Array literals with computed elements of each kind: a site that sees 1 kind, then another one; `{}`, RegExp
// literals and the iterator of an Array in the same loops.
const out = [];
const show = (a) => Array.isArray(a) ? '[' + Array.from(a, (x, i) => (i in a ? show(x) : '_')).join() + ']' : typeof a === 'string' ? JSON.stringify(a) : Object.is(a, -0) ? '-0' : typeof a === 'object' && a ? '{' + Object.keys(a) + '}' : String(a);
const VALUES = [0, 1, -5, 2147483647, 2147483648, 0.5, -0, NaN, Infinity, 'text', '', true, false, null, undefined, {}, {a: 1}, [], [1], 5n, Symbol('s'), () => 1];
const makers = () => ['[x]', '[x, y]', '[1, x]', '[x, 2.5, y]', '["s", x, , y]', '[x, , y]', '[[x], [y, x]]', '[x, ...[y], x]', '[...[x, y], y]', '[x, {a: y}, x]', '[1.5, x]', '[, x]'].map((s) => new Function('x', 'y', 'return ' + s + ';'));
for (const v of VALUES) {
  const r = [];
  for (const f of makers()) {
    let a; for (let k = 0; k < 20; k++) a = f(v, v);
    r.push(show(a), show(f(v, 1)), show(f(1, v)), show(f('t', v)), show(f(0.25, 3)));
    a.push(v); a[0] = 'changed'; r.push(show(a), show(f(v, v)));
  }
  out.push(r.join(' '));
}
// Each literal is a new Array: a change of one is not in the next one.
{
  const f = (x) => [x, [x], {}], g = () => ({}), h = () => /a(b)?/g; const all = [];
  for (let k = 0; k < 300; k++) { const a = f(k); a[1].push('more'); a[2].p = k; const o = g(); o.q = k; const r = h(); r.lastIndex = k; r.own = k; all.push(a, o, r); }
  const again = [f(1), g(), h()];
  out.push(show(again[0]), Object.keys(again[1]).length, again[2].lastIndex, again[2].own, all[0] === all[3], all[898].q, all[899].lastIndex, all[897][2].p, Object.getPrototypeOf(again[1]) === Object.prototype);
}
// `{}` after a change of its prototype, and with many properties.
{
  const g = () => { const o = {}; o.a = 1; o.b = 2; return o; }; let o;
  for (let k = 0; k < 100; k++) o = g();
  Object.prototype.above = 'seen'; const keys = []; for (const k in g()) keys.push(k); out.push(keys.join(), {}.above);
  Object.defineProperty(Object.prototype, 'a', {set(v) { out.push('set ' + v); }, configurable: true}); out.push(Object.keys(g()).join());
  delete Object.prototype.a; delete Object.prototype.above; out.push(Object.keys(g()).join());
  const many = {}; for (let k = 0; k < 40; k++) many['k' + k] = k; out.push(Object.keys(many).length);
}
// RegExp literals with an exec, in a loop and with a changed prototype.
{
  const f = (s) => /(\w)(\d)?/y.exec(s), g = (s) => { const r = /b+/g; r.test(s); return r.lastIndex; }; const r = [];
  for (let k = 0; k < 100; k++) { f('a1'); g('abbb'); }
  r.push(f('a1').join(), g('abbb'), g('xbx'), String(/[/]\//gi), /x/.flags, /\u{61}/u.test('a'), /a/ === /a/);
  const exec = RegExp.prototype.exec; RegExp.prototype.exec = function (s) { r.push('mine'); return exec.call(this, s); }; r.push(/c/.test('c')); RegExp.prototype.exec = exec; r.push(/c/.test('c'));
  out.push(r.join(' '));
}
// for-of over Arrays: plain, with a hole, that grows, with an iterator of its own, in a class, after a change of
// the iterator of all Arrays.
{
  const f = (a) => { let s = ''; for (const x of a) { s += String(x) + ','; if (x === 'grow' && a.length < 6) a.push('grow'); if (x === 'stop') break; } return s; };
  class My extends Array {} class Two extends Array { *[Symbol.iterator]() { yield 'two'; yield this.length; } }
  const own = [1, 2]; own[Symbol.iterator] = function* () { yield 'own'; };
  const lists = () => [[1, 2, 3], [], [1, , 3], ['grow'], ['a', 'stop', 'b'], own, My.of(4, 5), Two.of(4, 5), Object.freeze([7, 8]), [0.5, 1.5], 'text', new Set([1, 1, 2]), new Map([[1, 2]]), new Uint8Array(2)];
  for (let k = 0; k < 60; k++) lists().map(f);
  out.push(lists().map(f).join('|'));
  const each = Array.prototype[Symbol.iterator];
  Array.prototype[Symbol.iterator] = function () { out.push('changed'); return each.call(this); }; const s = f([1, 2]); Array.prototype[Symbol.iterator] = each; out.push(s, f([1, 2]));
  const steps = Object.getPrototypeOf([][Symbol.iterator]()), next = steps.next; let n = 0;
  steps.next = function () { n++; return next.call(this); }; const t = f([1, 2]); steps.next = next; out.push(t, n, f([1, 2]));
  for (const bad of [null, undefined, 5, {}, {[Symbol.iterator]: 1}]) try { f(bad); } catch (e) { out.push(e.constructor.name + ' ' + e.message); }
}
print(out.join('\n'));
