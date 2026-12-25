// Places and sizes from the script on a view that is detached, resized or shared: no byte outside of
// the view is read or written, also when an argument changes the view while it is converted.
// stress-every: 18
'use strict';
const show = (f) => { try { const v = f(); console.log(v); } catch (e) { console.log('throws', e.name); } };
const gone = () => { const a = new ArrayBuffer(16); const v = Buffer.from(a); a.transfer(); return v; };
const huge = [-1, -Infinity, 2 ** 31, 2 ** 32, 2 ** 32 + 1, 2 ** 53, Infinity, NaN, 1e300, -(2 ** 53), 0.5, '7', undefined, null, {}];
{
  const g = gone();
  show(() => [g.length, g.toString(), g.toString('hex', 0, 9), g.equals(Buffer.alloc(0)), g.compare(Buffer.from('a'))].join());
  show(() => [g.slice(0, 5).length, g.copy(Buffer.alloc(4)), Buffer.from('ab').copy(g), g.indexOf('a'), g.write('abc')].join());
  show(() => Buffer.byteLength(g));
}
// The same calls on a view of the middle of a buffer: the bytes around it stay.
const around = Buffer.alloc(32, '-');
const mid = around.subarray(8, 24);
for (const n of huge) for (const m of [undefined, 3, ...huge.slice(0, 6)]) {
  for (const f of [() => mid.write('abcdefghijklmnopqrstuvwxyz', n, m), () => mid.fill('Q', n, m), () => Buffer.alloc(40, 'z').copy(mid, n, 0, m),
    () => mid.copy(Buffer.alloc(4), 0, n, m), () => mid.toString('latin1', n, m), () => mid.compare(mid, n, m), () => mid.indexOf('Q', n), () => mid.lastIndexOf('Q', n), () => mid.subarray(n, m).length]) {
    try { f(); } catch (e) { if (!(e instanceof RangeError || e instanceof TypeError)) throw e; }
  }
  if (around.toString('latin1', 0, 8) + around.toString('latin1', 24) !== '-'.repeat(16)) throw new Error(`the bytes around the view changed: ${String(n)} ${String(m)}`);
}
console.log('the bytes around the view are the same');
// An argument that detaches or shrinks the buffer in its valueOf.
for (const how of ['transfer', 'resize']) {
  for (const [name, call] of Object.entries({
    toString: (v, evil) => v.toString('latin1', evil, 16), write: (v, evil) => v.write('abc', evil), fill: (v, evil) => v.fill(65, evil), copyTo: (v, evil) => Buffer.from('abcd').copy(v, evil),
    copyFrom: (v, evil) => v.copy(Buffer.alloc(16), 0, evil), subarray: (v, evil) => v.subarray(evil, 16).length, indexOf: (v, evil) => v.indexOf(evil), concat: (v) => Buffer.concat([v, Buffer.from('x')], 20).length,
  })) {
    const a = new ArrayBuffer(16, { maxByteLength: 32 }); const v = Buffer.from(a);
    const evil = { valueOf() { if (how === 'transfer') a.transfer(); else a.resize(2); return 1; } };
    let r; try { r = call(v, evil); r = typeof r; } catch (e) { r = e instanceof Error ? 'throws' : e; }
    if (a.byteLength > 16 || v.length > 16) r += ' LONGER';
    console.log(how, name, typeof r);
  }
}
{
  const a = new ArrayBuffer(4, { maxByteLength: 64 }); const v = Buffer.from(a); v.fill('ab');
  a.resize(8); show(() => [v.length, v.toString('latin1').length].join()); a.resize(3); show(() => [v.length, v.toString('latin1'), v.indexOf('b')].join()); a.resize(0); show(() => v.length);
  const t = Buffer.from(a, 0); a.resize(10); show(() => t.length);
  const s = new SharedArrayBuffer(6); const u = Buffer.from(s); u.write('shared'); show(() => [u.toString(), Buffer.concat([u, u]).toString(), u.equals(Buffer.from('shared')), u.indexOf('red'), u.subarray(2).toString('base64'), u.compare(Buffer.from('shares'))].join());
}
{ // The pool holds the bytes of other Buffers: nobody can transfer it away.
  const a = Buffer.from('first'), b = Buffer.from('second');
  show(() => { try { structuredClone(a, { transfer: [a.buffer] }); } catch (e) { return [e.name, e.code, e.message].join(); } });
  show(() => a.buffer.transfer()); show(() => a.buffer.transferToFixedLength(3)); show(() => [a.buffer === b.buffer, a.buffer.byteLength > 5, a.toString(), b.toString()].join());
  const own = Buffer.alloc(6, 'q'); show(() => [structuredClone(own.buffer, { transfer: [own.buffer] }).byteLength, own.length].join());
}
