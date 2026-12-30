// stress-every: 7
// The bytes of a Uint8Array that toString() of a URLSearchParams gives: on a shared buffer, on one that grew
// or shrank, and on one that is detached.
const usp = (v) => { const p = new URLSearchParams(); p.toString = () => v; return p; };
const show = async (name, f) => { let r; try { const x = await Promise.race([f(), new Promise((ok) => setTimeout(ok, 50, 'not settled'))]); r = JSON.stringify(typeof x === 'string' ? x : [...x]); } catch (e) { r = `${e.name}: ${e.message}`; } print(name, r); };
const filled = (B, o, ...a) => { const b = new B(8, o); new Uint8Array(b).set([65, 66, 67, 68, 69, 70, 71, 72]); return new Uint8Array(b, ...a); };
const cases = {
  'shared, 4 zeros': () => new Uint8Array(new SharedArrayBuffer(4)),
  'growable, grown': () => { const v = filled(SharedArrayBuffer, { maxByteLength: 16 }); v.buffer.grow(12); return v; },
  'tracks the length, shrunk': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }); v.buffer.resize(3); return v; },
  'tracks the length from 2, shrunk': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }, 2); v.buffer.resize(3); return v; },
  'tracks the length from 4, out of bounds': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }, 4); v.buffer.resize(3); return v; },
  'fixed length, in bounds': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }, 1, 2); v.buffer.resize(3); return v; },
  'fixed length, out of bounds': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }, 1, 4); v.buffer.resize(3); return v; },
  'to 0': () => { const v = filled(ArrayBuffer, { maxByteLength: 16 }); v.buffer.resize(0); return v; },
  'detached': () => { const v = filled(ArrayBuffer); structuredClone(v.buffer, { transfer: [v.buffer] }); return v; },
  'a subclass': () => new (class extends Uint8Array {})([65, 66]),
  'a Buffer': () => Buffer.from('AB'),
};
(async () => {
  for (const [name, make] of Object.entries(cases)) {
    await show(`${name}, text`, () => new Response(usp(make())).text());
    await show(`${name}, bytes`, () => new Request('http://a/', { method: 'POST', body: usp(make()) }).bytes());
    await show(`${name}, clone`, () => { const r = new Response(usp(make())); r.clone(); return r.text(); });
  }
  for (const [name, o, later] of [['shrunk later', { maxByteLength: 16 }, (b) => b.resize(3)], ['changed later', undefined, (b) => new Uint8Array(b).fill(90)]])
    await show(name, () => { const v = filled(ArrayBuffer, o); const r = new Response(usp(v)); later(v.buffer); return r.text(); });
})();
