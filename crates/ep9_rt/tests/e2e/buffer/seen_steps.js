// Steps that a program sees only with a receiver, a list or a member of its own: a receiver with no `length`, a list whose `length` is
// no number, an item that is read twice, a setter for an index, `Buffer.allocUnsafeSlow` behind a long text, a getter for `Buffer.alloc`.
// stress-every: 25
// node: 24.22.1
'use strict';
const { StringDecoder } = require('string_decoder');
let log = [];
const show = (what, f) => { log = []; let r; try { r = f(); r = r instanceof Uint8Array ? `<${Array.from(r).join(' ')}>` : typeof r === 'object' ? JSON.stringify(r) : r; } catch (e) { r = `${e.name} ${e.code} ${e.message}`; } console.log(what, '|', log.join(' '), '|', r); };
const over = (o, k, d, f) => { const old = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, { __proto__: null, configurable: true, ...d }); try { return f(); } finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } };
const P = Buffer.prototype, S = StringDecoder.prototype, b = Buffer.from('abcdef');
// `validateOffset(end, 'end', 0, buf.length)`: with no `length` the limit is the default one.
const views = { DataView: () => new DataView(new ArrayBuffer(6), 1), object: () => ({}), number: () => 5, 'own length': () => Object.defineProperty(Buffer.from('abcdef'), 'length', { value: undefined }), 'length NaN': () => ({ length: NaN }), 'length text': () => ({ length: '3' }) };
for (const [name, make] of Object.entries(views)) {
  for (const a of [[b, 0, 1, 0, 1], [b, 0, 1, 0, 9], [b, undefined, undefined, undefined, 2], [b, 0, 1, 0, -1], [b, 0, 1, 0, 1.5]]) show(`compare ${name} ${a.slice(1)}`, () => P.compare.apply(make(), a));
  for (const a of [[1, 0, 1], ['xy', 0, 3], ['7a', 1, 3, 'hex'], [{}, 0, 1], [1, 0, -1], [1, 2, 1], ['xy', 0, 9]]) show(`fill ${name} ${a.slice(1)}`, () => { const v = make(), r = P.fill.apply(v, a); return ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : r === v; });
}
show('compare with a target', () => b.compare(views['own length'](), 0, 6));
// Only a whole number is compared with a `length` that is an object; the message has its text.
const own = (v) => ({ length: { valueOf() { log.push('valueOf'); return v; }, toString() { log.push('toString'); return 'text'; } } });
for (const [n, end] of [[3, 1], [3n, 1], [3, 4], [3, -1], [3, 1.5], [3, 'x']]) {
  show(`fill length object ${typeof n} ${end}`, () => P.fill.call(own(n), 1, 0, end));
  show(`compare length object ${typeof n} ${end}`, () => P.compare.call(own(n), b, 0, 1, 0, end));
}
// Buffer.concat: `list.length === 0`, and the second read of an item for the error.
const list = (length, ...items) => new Proxy(items, { get(t, k) { log.push(String(k)); return k === 'length' ? length : t[k]; } });
for (const n of ['0', null, 0, '1', NaN]) { show(`concat length ${n}`, () => Buffer.concat(list(n, Buffer.from('a')))); show(`concat length ${n}, 3`, () => Buffer.concat(list(n, Buffer.from('a')), 3)); }
for (const a of [[], [5]]) show(`concat item ${a}`, () => { const l = [b, 0]; Object.defineProperty(l, 1, { get() { log.push('1'); return 5; } }); return Buffer.concat(l, ...a); });
// toJSON: `data[i] = this[i]`.
show('toJSON setter', () => over(Array.prototype, 1, { get() { return 'g'; }, set(v) { log.push(`set ${v}`); } }, () => { const j = Buffer.from('abc').toJSON(); return [Object.keys(j.data).join(), j.data[1], j.data.length].join(' '); }));
show('toJSON fixed', () => over(Array.prototype, 1, { value: 1, writable: false }, () => { try { Buffer.from('abc').toJSON(); } catch (e) { return e.name; } }));
show('toJSON', () => Buffer.from('abc').toJSON());
// A long text asks the public Buffer.allocUnsafeSlow for the memory.
const long = 'x'.repeat(40000), slow = Buffer.allocUnsafeSlow;
const spy = (f) => ({ writable: true, value(n) { log.push(`slow ${n} ${this === Buffer}`); return f(n); } });
show('long text', () => over(Buffer, 'allocUnsafeSlow', spy((n) => slow(n)), () => [Buffer.from(long).length, Buffer.from('61'.repeat(40000), 'hex').toString('latin1', 0, 3), Buffer.from('!'.repeat(40000), 'base64').length, Buffer.from('short').length].join()));
show('long text, other view', () => over(Buffer, 'allocUnsafeSlow', spy((n) => new Uint8Array(n)), () => { const r = Buffer.from(long), q = Buffer.from(`${'YWJj'.repeat(9000)}  `, 'base64'); return [r.constructor.name, r.length, r[9], q.constructor.name, q.length].join(); }));
show('long text, throws', () => over(Buffer, 'allocUnsafeSlow', spy(() => { throw new Error('mine'); }), () => Buffer.from(long)));
show('long text, no function', () => over(Buffer, 'allocUnsafeSlow', { value: 1 }, () => Buffer.from(long)));
show('long text, no view', () => over(Buffer, 'allocUnsafeSlow', spy(() => ({})), () => Buffer.from(long)));
show('long text, null', () => over(Buffer, 'allocUnsafeSlow', spy(() => null), () => Buffer.from(long)));
show('long text, own byteLength', () => over(Buffer, 'allocUnsafeSlow', spy((n) => Object.defineProperty(slow(n), 'byteLength', { get() { log.push('byteLength'); return n; } })), () => Buffer.from(long).length));
for (const [text, enc] of [['\xe9'.repeat(20000), 'utf8'], [long, 'latin1'], [long, 'ascii'], ['\xe9'.repeat(40000), 'utf16le'], ['ab'.repeat(40000), 'hex'], ['YWJj'.repeat(20000), 'base64']]) {
  show(`long text, less memory, ${enc}`, () => over(Buffer, 'allocUnsafeSlow', spy((n) => slow(n - 3)), () => { const r = Buffer.from(text, enc); return [r.length, r[r.length - 1], r.buffer.byteLength].join(); }));
}
// StringDecoder: one read of `Buffer.alloc`, two of the state in `write`.
show('alloc getter', () => { const { alloc } = Buffer; return over(Buffer, 'alloc', { get() { log.push('alloc'); return alloc; } }, () => new StringDecoder('hex').write(b)); });
show('other alloc', () => over(Buffer, 'alloc', { get() { log.push('alloc'); return () => { log.push('call'); return new Uint8Array(7); }; } }, () => new StringDecoder('hex').write(b)));
const key = Object.getOwnPropertySymbols(new StringDecoder())[0];
show('state getter', () => { const d = new StringDecoder('utf8'), v = d[key]; Object.defineProperty(d, key, { get() { log.push('state'); return v; } }); return [d.write(b), d.end(Buffer.from([0xe2])), d.lastNeed].join(); });
for (const v of [0, null, '']) show(`state ${JSON.stringify(v)}`, () => { const d = new StringDecoder('utf8'); d[key] = v; return d.write(b); });
for (const o of [{}, 5, { [key]: null }]) show(`lastChar ${JSON.stringify(o)}`, () => S.__lookupGetter__('lastChar').call(o));
// A text of util.inspect that is longer than a string can be: an error before the text is made.
show('inspect all', () => { const lib = require('buffer'), max = lib.INSPECT_MAX_BYTES; lib.INSPECT_MAX_BYTES = Infinity; try { return [Buffer.from([0, 15, 16, 171, 255]).inspect(), Buffer.alloc(2 ** 28).inspect().length]; } finally { lib.INSPECT_MAX_BYTES = max; } });
// `slice` of views whose `subarray` is found in another place.
show('slice places', () => { const own = Buffer.from('abcd'); own.x = 1; const kid = Object.setPrototypeOf(Buffer.from('abcd'), { __proto__: P }), u8 = new Uint8Array([97, 98]), mine = Object.setPrototypeOf(Buffer.from('abcd'), { __proto__: P, get subarray() { log.push('subarray'); return (x) => x; } }); return [own.slice(1), own.slice(1).x, kid.slice(1), Object.getPrototypeOf(kid.slice(1)) === P, P.slice.call(u8, 1), P.slice.call(u8, 1).constructor.name, mine.slice(3)].join(); });
