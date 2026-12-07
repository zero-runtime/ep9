// structuredClone of ArrayBuffers, SharedArrayBuffers and views, and the transfer list (map M4
// W6, piece P1 CLONE).
const log = (...a) => console.log(...a);
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message); } };
t('ab', () => { const b = new Uint8Array([1, 2, 3, 4, 5, 6, 7]).buffer; const c = structuredClone(b); return [...new Uint8Array(c)].join() + ' ' + (c !== b) + ' ' + c.resizable; });
t('ab empty', () => structuredClone(new ArrayBuffer(0)).byteLength);
t('rab', () => { const b = new ArrayBuffer(3, { maxByteLength: 16 }); new Uint8Array(b).set([7, 8, 9]); const c = structuredClone(b); c.resize(5); return [...new Uint8Array(c)].join() + ' ' + c.maxByteLength; });
t('views', () => { const b = new ArrayBuffer(16); new Uint8Array(b).set([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]); const o = { a: new Int16Array(b, 2, 3), d: new DataView(b, 4, 8), f: new Float64Array(b, 8, 1), q: new BigInt64Array(b, 0, 2) }; const c = structuredClone(o); return [c.a.constructor.name, c.a.byteOffset, c.a.length, [...c.a].join(':'), c.d.byteOffset, c.d.byteLength, c.f[0] === o.f[0], c.q[1], c.a.buffer === c.d.buffer, c.a.buffer.byteLength].join(); });
t('all kinds', () => [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array].map((C) => { const c = structuredClone(new C([1, 2])); return c.constructor.name + ':' + [...c].join('.'); }).join(' '));
t('bigint kinds', () => [BigInt64Array, BigUint64Array].map((C) => { const c = structuredClone(new C([1n, 2n])); return c.constructor.name + ':' + [...c].join('.'); }).join(' '));
t('rab views', () => { const b = new ArrayBuffer(4, { maxByteLength: 16 }); const o = { t: new Uint8Array(b), f: new Uint8Array(b, 0, 2), d: new DataView(b), e: new DataView(b, 1, 2) }; const c = structuredClone(o); c.t.buffer.resize(8); return [c.t.length, c.f.length, c.d.byteLength, c.e.byteLength, c.t.buffer.resizable, c.t.buffer === c.d.buffer].join(); });
t('view then buffer', () => { const b = new ArrayBuffer(4); const c = structuredClone([new Uint8Array(b), b]); return c[0].buffer === c[1]; });
t('detached', () => { const b = new ArrayBuffer(4); structuredClone(b, { transfer: [b] }); structuredClone(b); });
t('detached view', () => { const b = new ArrayBuffer(4); const u = new Uint8Array(b); structuredClone(b, { transfer: [b] }); structuredClone(u); });
t('oob view', () => { const b = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new Uint8Array(b, 4, 4); b.resize(2); structuredClone(u); });
t('oob dataview', () => { const b = new ArrayBuffer(8, { maxByteLength: 8 }); const u = new DataView(b, 4, 4); b.resize(2); structuredClone(u); });
t('sab', () => { const b = new SharedArrayBuffer(4); const c = structuredClone({ a: b, b, v: new Int32Array(b) }); new Int32Array(c.a)[0] = 7; return [c.a === c.b, c.v.buffer === c.a, c.a !== b, new Int32Array(b)[0]].join(); });
t('sab growable view', () => { const b = new SharedArrayBuffer(2, { maxByteLength: 8 }); const c = structuredClone(new Uint8Array(b)); b.grow(4); return [c.buffer.growable, c.length].join(); });
t('transfer', () => { const b = new ArrayBuffer(4); new Uint8Array(b)[0] = 9; const c = structuredClone(b, { transfer: [b] }); return [b.byteLength, b.detached, c.byteLength, new Uint8Array(c)[0]].join(); });
t('transfer view', () => { const b = new ArrayBuffer(4); const u = new Uint8Array(b); u[0] = 9; const c = structuredClone(u, { transfer: [b] }); return [b.byteLength, c[0], c.buffer.byteLength].join(); });
t('transfer rab', () => { const b = new ArrayBuffer(4, { maxByteLength: 8 }); const c = structuredClone(b, { transfer: [b] }); return [b.byteLength, c.byteLength, c.resizable, c.maxByteLength].join(); });
t('transfer not in value', () => { const b = new ArrayBuffer(4); const c = structuredClone(1, { transfer: [b] }); return [b.byteLength, c].join(); });
t('transfer twice in value', () => { const b = new ArrayBuffer(4); const c = structuredClone([b, b], { transfer: [b] }); return [c[0] === c[1], c[0].byteLength].join(); });
t('transfer set', () => { const b = new ArrayBuffer(2); const c = structuredClone(b, { transfer: new Set([b]) }); return b.byteLength + ' ' + c.byteLength; });
t('transfer getter detaches', () => { const b = new ArrayBuffer(4); const o = { get a() { structuredClone(b, { transfer: [b] }); return 1; }, b }; const c = structuredClone(o, { transfer: [b] }); return [b.byteLength, c.b.byteLength].join(); });
t('transfer error keeps', () => { const b = new ArrayBuffer(4); try { structuredClone({ b, f() {} }, { transfer: [b] }); } catch (e) { return b.byteLength + ' ' + e.name; } });
t('transfer object', () => structuredClone(1, { transfer: [{}] }));
t('transfer view entry', () => structuredClone(1, { transfer: [new Uint8Array(1)] }));
