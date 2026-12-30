// A program that changes the builtins before the first use of Buffer: Buffer has the functions of before, as node.
const T = Object.getPrototypeOf(Uint8Array.prototype), out = [];
const show = (n, f) => { try { out.push(`${n} ${f()}`); } catch (e) { out.push(`${n} ${e && e.name} ${e && e.message}`); } };
const old = {}; for (const k of ['set', 'fill', 'subarray', 'slice']) { old[k] = T[k]; T[k] = function () { throw new Error('mine ' + k); }; }
const len = Object.getOwnPropertyDescriptor(T, 'length'); let n = 0; Object.defineProperty(T, 'length', { configurable: true, get() { n++; return len.get.call(this); } });
const vo = Object.prototype.valueOf; let m = 0; Object.prototype.valueOf = function () { m++; return vo.call(this); };
show('from list', () => Buffer.from([1, 2, 3]).join()); show('from u16', () => Buffer.from(new Uint16Array([1, 300])).join()); show('from buf', () => { const b = Buffer.from('ab'); n = m = 0; const r = Buffer.from(b).join(); return r + ' ' + n + ' ' + m; });
show('concat', () => Buffer.concat([new Uint8Array(2), Buffer.from('x')]).join()); show('alloc', () => Buffer.alloc(3, 7).join()); show('alloc text', () => Buffer.alloc(3, 'a').join()); show('fill', () => Buffer.alloc(3).fill(1).join());
show('slice', () => Buffer.from('abc').slice(1).join()); show('subarray', () => Buffer.from('abc').subarray(1).join()); show('copy', () => { const u = new Uint16Array([1, 300]), t = Buffer.alloc(4); Buffer.prototype.copy.call(u, t); return t.join(); });
show('decoder', () => { const { StringDecoder } = require('string_decoder'); const d = new StringDecoder(); return d.write(Buffer.from('abc')) + d.lastChar.length; });
Object.prototype.valueOf = vo; Object.defineProperty(T, 'length', len); Object.assign(T, old); console.log(out.join('\n'));
