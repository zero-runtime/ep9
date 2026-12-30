// StringDecoder: the object that the constructor makes, a call with no `new`, subclasses, members that a program replaces, the bytes of
// the state, bad input.
// node: 24.22.1
'use strict';
const { StringDecoder } = require('string_decoder');
let log = [];
const show = (what, f) => { log = []; let r; try { r = f(); } catch (e) { r = `${e.name} ${e.code} ${e.message}`; } console.log(what, ...(log.length ? [log.join(' ')] : []), r); };
const P = StringDecoder.prototype, state = (d) => d[Object.getOwnPropertySymbols(d)[0]];
for (const e of [undefined, null, '', 'UTF-8', 'uTf8', 'ucs2', 'UCS-2', 'utf-16LE', 'latin1', 'BINARY', 'ascii', 'hex', 'base64', 'BASE64url']) { const d = new StringDecoder(e); console.log(e, d.encoding, state(d), Reflect.ownKeys(d).length); }
for (const e of ['nope', 'utf 8', 5, 0, true, false, {}, [], ['utf8'], ['hex'], ['h', 'x'], Symbol('x'), 5n, () => 1, { length: 4, toString: () => 'UTF8' }, { length: 3, toString: () => 'utf8' }, new String('hex')]) show('encoding', () => new StringDecoder(e).encoding);
show('length', () => new StringDecoder({ get length() { log.push('length'); return 3; }, toString() { log.push('text'); return 'HEX'; } }).encoding);
// A class of the old form.
function Old(enc) { this.first = 1; StringDecoder.call(this, enc); } Object.setPrototypeOf(Old.prototype, P);
{ const o = new Old('utf16le'); console.log(o, o instanceof StringDecoder, o.write(Buffer.from([0x41])) + o.write(Buffer.from([0, 0x42])) + '|' + o.end()); }
show('no new', () => StringDecoder('hex')); show('this 1', () => StringDecoder.call(1, 'hex')); show('frozen', () => StringDecoder.call(Object.freeze({}), 'hex')); show('null object', () => { const o = Object.create(null); StringDecoder.call(o); return Reflect.ownKeys(o).map(String).join(); });
class Sub extends StringDecoder { constructor(e) { super(e); this.mine = 1; } write(b) { log.push('write'); return `<${super.write(b)}>`; } }
{ const s = new Sub(); console.log(s, s instanceof Sub); show('sub write', () => s.write(Buffer.from('a\u20ac').subarray(0, 2))); show('sub end', () => s.end(Buffer.from('b'))); show('sub text', () => s.text(Buffer.from('xyz'), 1)); show('sub end 2', () => s.end()); }
show('setter', () => { const o = Object.create(P, { encoding: { set(v) { log.push(`set ${v}`); }, get() { log.push('get'); return 'latin1'; } } }); StringDecoder.call(o, 'hex'); return state(o); });
{ Object.defineProperty(P, 'encoding', { configurable: true, set(v) { log.push(`proto ${v}`); }, get() { return 'ascii'; } }); show('proto setter', () => { const d = new StringDecoder('hex'); return [Object.hasOwn(d, 'encoding'), state(d)[6]].join(); }); delete P.encoding; }
{ const alloc = Buffer.alloc; Buffer.alloc = function (...a) { log.push(`alloc ${a} ${this === Buffer}`); return alloc.apply(this, a); }; show('alloc', () => new StringDecoder('hex').encoding); Buffer.alloc = () => new Uint8Array(9); show('alloc 9', () => state(new StringDecoder('hex')).join()); Buffer.alloc = 1; show('alloc 1', () => new StringDecoder()); Buffer.alloc = alloc; }
{ const p = StringDecoder.prototype; StringDecoder.prototype = { mine: 1 }; show('prototype', () => { const d = new StringDecoder(); return [d.mine, d.write, d.encoding].join(); }); StringDecoder.prototype = p; }
show('new.target', () => { const d = Reflect.construct(StringDecoder, ['hex'], Array); return [Array.prototype === Object.getPrototypeOf(d), d.encoding].join(); });
{ const d = new StringDecoder(); d.write(Buffer.from([0xe2, 0x82])); console.log(d.lastChar, d.lastNeed, d.lastTotal, d.lastChar.buffer === state(d).buffer, Buffer.isBuffer(d.lastChar)); d.lastChar[1] = 0x83; show('a written state', () => d.write(Buffer.from([0xac]))); d.encoding = 'hex'; show('encoding written', () => d.write(Buffer.from('hi'))); }
{ const d = new StringDecoder(); d.write = (b) => { log.push('own'); return 7; }; d.lastTotal; state(d)[5] = 1; state(d)[0] = 0x41; show('own write', () => d.end(Buffer.from('a'))); show('own write', () => d.end(Buffer.from('a'))); show('own text', () => d.text(Buffer.from('a'))); d.write = 1; show('write 1', () => d.end(1)); show('write 1', () => d.text(Buffer.from('a'))); }
for (const v of [undefined, null, {}, 5]) { show('write', () => P.write.call(v, Buffer.from('a'))); show('write text', () => P.write.call(v, 'text')); show('end', () => P.end.call(v)); show('text', () => P.text.call(v, Buffer.from('a'))); show('need', () => P.__lookupGetter__('lastNeed').call(v)); show('total', () => P.__lookupGetter__('lastTotal').call(v)); }
{ const d = new StringDecoder('utf8'); for (const v of [undefined, null, 5, {}, [1], new ArrayBuffer(2)]) { show('write', () => d.write(v)); show('end', () => d.end(v)); } show('text', () => d.text()); show('text', () => d.text(5)); show('text', () => d.text(Buffer.from('abcd'), 2)); show('u16', () => d.write(new Uint16Array([0x4241, 0x4443])));
  const gone = Buffer.from(new ArrayBuffer(4)); structuredClone(gone.buffer, { transfer: [gone.buffer] }); show('gone', () => `[${d.write(gone)}]`); show('shared', () => { const u = new Uint8Array(new SharedArrayBuffer(3)); u.set([0x61, 0xc3, 0xa9]); return d.write(u); }); }
{ const long = Buffer.from('\u20ac'.repeat(1000)), d = new StringDecoder(); let out = ''; for (let i = 0; i < long.length; i += 700) out += d.write(long.subarray(i, i + 700)); console.log(out === long.toString(), d.end() === ''); const one = d.write(long.subarray(0, 599)) + d.write(long.subarray(599)); console.log(one === long.toString(), d.write(Buffer.from('x'.repeat(600))).length); }
{ // The sizes around the small ones, chunks that are no Buffer, a chunk whose bytes are gone, a state that a program writes.
  const d = new StringDecoder(), k = Object.getOwnPropertySymbols(d)[0], state = () => [...d[k]].join(' ');
  for (const n of [0, 1, 511, 512, 513, 5000]) { const t = d.write(Buffer.alloc(n, 'abcdefg')); console.log(n, t.length, t.slice(-3), state()); }
  for (const n of [511, 512, 513]) { const t = d.write(Buffer.concat([Buffer.alloc(n - 1, 'x'), Buffer.from([0xE2])])); console.log(n, t.length, state(), d.write(Buffer.from([0x82, 0xAC, 0x61])), state()); }
  console.log(d.write(new Uint16Array([0x6261, 0x6463])), d.write(new DataView(new ArrayBuffer(3), 1)).length, d.write(new Uint8Array([97, 98]).subarray(1)));
  const gone = new Uint8Array([97, 98]); structuredClone(gone.buffer, { transfer: [gone.buffer] }); console.log(JSON.stringify(d.write(gone)), state());
  d[k][4] = 1; d[k][5] = 0; console.log(JSON.stringify(d.write(Buffer.from('ab'))), state()); d[k][6] = 4; console.log(d.write(Buffer.from([0xE9])), d.encoding, d.lastNeed, d.lastTotal);
  d.x = 1; console.log(d.write(Buffer.from('ab')), JSON.stringify(d.end()), d.lastNeed); const e = Object.create(new StringDecoder()); console.log(e.write(Buffer.from('ab')), JSON.stringify(e.end()), e.lastNeed);
}
