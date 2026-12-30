// Members of Buffer that a program replaces, in the places where node reads them, and subclasses.
// stress-every: 15
'use strict';
// (console.log itself uses Buffer: the lines are written at the end)
const { format } = require('util'), out = [], say = (...a) => { out.push(format(...a)); };
const show = (what, f) => { try { say(what, f()); } catch (e) { say(what, e.name, e.code, e.message); } };
const over = (o, k, v, f) => { const d = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, { value: v, writable: true, configurable: true }); try { f(); } finally { if (d) Object.defineProperty(o, k, d); else delete o[k]; } };
process.emitWarning = (...a) => say('warning', a.slice(1).join());
over(Buffer, 'alloc', function (...a) { return `alloc ${a.length} ${this === Buffer} ${a}`; }, () => { show('Buffer(3)', () => Buffer(3)); show('new Buffer(3)', () => typeof new Buffer(3)); });
over(Buffer, 'alloc', () => 5, () => { const b = new Buffer(3); say(typeof b, b instanceof Buffer, Object.getPrototypeOf(b) === Buffer.prototype); });
over(Buffer, 'alloc', 1, () => show('no function', () => Buffer(3)));
over(Buffer, 'from', function (...a) { return ['from', a.length, this === Buffer, ...a]; }, () => { show('Buffer(a)', () => Buffer('a', 'hex')); show('Buffer()', () => Buffer()); });
over(Buffer, 'from', null, () => show('no function', () => Buffer('a')));
over(Buffer, Symbol.hasInstance, (v) => v === 7, () => { say(Buffer.isBuffer(7), Buffer.isBuffer(Buffer.alloc(1)), Buffer.prototype.__lookupGetter__('parent').call(Buffer.alloc(1))); });
over(Buffer, Symbol.hasInstance, undefined, () => say(Buffer.isBuffer(7), Buffer.isBuffer(Buffer.alloc(1))));
over(Buffer, Symbol.hasInstance, 1, () => { try { Buffer.isBuffer(7); } catch (e) { say(e.name); } });
{ const p = Buffer.prototype, b = Buffer.alloc(1); Buffer.prototype = Array.prototype; say(Buffer.isBuffer([]), Buffer.isBuffer(b), Buffer.isBuffer(Buffer.from('x')), Object.getPrototypeOf(Buffer.from('x')) === p); Buffer.prototype = 1; show('prototype 1', () => Buffer.isBuffer([])); show('prototype 1', () => Buffer.isBuffer(1)); Buffer.prototype = p; }
{ // The pool has the size that `Buffer.poolSize` has when it is made; the limit is that of now.
  const size = Buffer.poolSize; Buffer.poolSize = 64; const a = Buffer.from('x'.repeat(40)), b = Buffer.allocUnsafe(31), c = Buffer.allocUnsafe(32); say(a.buffer.byteLength, c.buffer.byteLength, c.byteOffset, b.length);
  Buffer.poolSize = 0; say(Buffer.from('ab').buffer.byteLength, Buffer.from([1, 2]).buffer.byteLength, Buffer.allocUnsafe(3).buffer.byteLength); Buffer.poolSize = 'x'; say(Buffer.from('ab').buffer.byteLength); Buffer.poolSize = size; }
{ // `slice` calls `this.subarray`; `equals`, `toString` and others do not look at `length`.
  const b = Buffer.from('abcdef'); b.subarray = function (...a) { return [this === b, ...a]; }; say(b.slice(1), b.slice(1, 2, 3)); b.subarray = 1; show('subarray 1', () => b.slice()); delete b.subarray;
  Object.defineProperty(b, 'length', { get() { say('length'); return 2; } });
  say(b.equals(Buffer.from('abcdef')), b.toString('latin1', 0, 1e10), b.write('xy', 4), b.toJSON().data.length, b.subarray(1).toString(), b.slice(1).toString(), b.indexOf('x'), b.includes('b'), b.lastIndexOf('b', undefined, 'latin1'), Buffer.concat([b, b]).length); show('from', () => Buffer.from(b).length);
  say(b.compare(Buffer.from('ab'), 0, 2), b.fill('z').toString('latin1', 0, 6));
}
{ // A subclass: the class of node's own results is Buffer; `new` gives no object of the subclass, as in node.
  class Sub extends Buffer { constructor(...a) { super(...a); this.made = true; } extra() { return this.length; } }
  const s = new Sub('abc'); say(s.constructor === Buffer, s.made, s instanceof Sub, s instanceof Buffer, s.toString(), Sub.from('a').constructor === Buffer, Sub.poolSize, Sub.isBuffer(s));
  function Old(...a) { const b = Buffer.apply(this, a); Object.setPrototypeOf(b, Old.prototype); return b; } Object.setPrototypeOf(Old.prototype, Buffer.prototype); Object.setPrototypeOf(Old, Buffer);
  const o = new Old('abcd'); say(o instanceof Old, Buffer.isBuffer(o), o.slice(1) instanceof Old, o.slice(1).toString(), o.map((x) => x + 1).toString(), Old.isBuffer(o));
  const F = Buffer[Symbol.species], f = new F(3); say(f, new F([1, 2]), new F(new ArrayBuffer(4), 1, 2).byteOffset, new (class extends F {})(2).length); show('species', () => F(1)); show('species', () => new F(-1));
  Object.defineProperty(Buffer, Symbol.species, { get: () => Uint8Array, configurable: true }); say(Buffer.from('ab').map((x) => x).constructor === Uint8Array, Buffer.from('ab').subarray(1).constructor === Buffer, Buffer.from('ab').slice(1).constructor === Buffer);
}
{ // The functions of Uint8Array that a program replaces later are not those that Buffer uses.
  const T = Object.getPrototypeOf(Uint8Array.prototype), names = ['set', 'fill', 'subarray', 'slice', 'join', Symbol.iterator]; const old = names.map((k) => T[k]); for (const k of names) T[k] = () => { throw new Error('mine'); };
  const n = Function.prototype[Symbol.hasInstance];
  const r = [Buffer.from([1, 2]), Buffer.concat([Buffer.from('a'), Buffer.from('b')]), Buffer.alloc(2, 1), Buffer.from('abc').slice(1), Buffer.from('abc').toJSON(), Buffer.from(new Uint16Array([1, 300])), Buffer.from({ length: 2, 0: 5, 1: '6' })];
  names.forEach((k, i) => { T[k] = old[i]; }); say(...r, n.call(Buffer, r[0]));
}
{ // `Buffer.from(view)` and `slice` read `valueOf`, `length` and `subarray` where a program has its own.
  const same = Object.prototype.valueOf, U = Uint8Array.prototype, T = Object.getPrototypeOf(U), log = []; const read = (o, k, v, f) => { const old = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, { configurable: true, get() { log.push(k); return v; } }); try { f(); } finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } say(log.splice(0).join(' ')); };
  const b = Buffer.from('abc'), from = () => show('from', () => Buffer.from(b).toString('latin1'));
  for (const o of [b, Buffer.prototype, U, T, Object.prototype]) read(o, 'valueOf', same, from); read(b, 'valueOf', () => 'xyz', from); read(U, 'valueOf', 1, from);
  for (const o of [b, Buffer.prototype, U, T]) read(o, 'length', 2, from); read(U, 'length', undefined, from); from();
  for (const o of [b, Buffer.prototype]) read(o, 'subarray', (...a) => a, () => say(b.slice(1)));
  const p = Buffer.from('abcd'); Object.setPrototypeOf(p, { __proto__: Buffer.prototype, subarray() { return 'mine'; } }); say(p.slice(1), Buffer.prototype.subarray.call(p, 1).toString(), Buffer.prototype.slice.call(new Uint8Array(3), 1), Buffer.from(p).toString());
  const q = Buffer.from('abcd'); q.x = 1; say(q.slice(1, -1), q.subarray(-3), q.slice(5), q.slice(3, 1), b.slice(-2), b.slice(5), b.slice(2, 1), b.slice(1.5), b.slice('1', '2'), b.slice(null, NaN), b.slice(1).x);
  Object.setPrototypeOf(p, null); try { Buffer.from(p); } catch (e) { say('no prototype', e.code); }
}
console.log(out.join('\n'));
