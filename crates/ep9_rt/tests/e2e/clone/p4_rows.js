// structuredClone (map M4 W6, piece P1 CLONE): the rows of the scout probe p4-clone.cjs that
// need no MessageChannel. Two rows are elsewhere: "message port in clone" needs MessageChannel
// (piece P3); "deep 1e5" is the unit test deep_graphs_give_range_error (src/clone/tests.rs),
// since --gc-stress collects before every allocation and 1e5 levels make 1e5 collections.
const log = (...a) => console.log(...a);
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.message); } };
t('-0', () => Object.is(structuredClone(-0), -0));
t('bigint', () => structuredClone(10n ** 30n) === 10n ** 30n);
t('boxed', () => [structuredClone(Object(1n)), structuredClone(new String('s')), structuredClone(new Boolean(false))].map(x => typeof x + ':' + Object.prototype.toString.call(x)).join(' '));
t('regexp lastIndex', () => { const r = /a/gy; r.lastIndex = 3; const c = structuredClone(r); return c.source + c.flags + ' li=' + c.lastIndex; });
t('array holes+props', () => { const a = [1, , 3]; a.x = 9; const c = structuredClone(a); return JSON.stringify(Object.keys(c)) + ' len=' + c.length + ' x=' + c.x + ' 1 in c=' + (1 in c); });
t('getter order', () => { const seen = []; const o = { get b() { seen.push('b'); return 2; }, a: 1, get c() { seen.push('c'); return 3; } }; const c = structuredClone(o); return JSON.stringify(c) + ' ' + seen.join(''); });
t('symbol key + nonenum', () => { const o = { [Symbol('s')]: 1 }; Object.defineProperty(o, 'h', { value: 2, enumerable: false }); return Object.getOwnPropertySymbols(structuredClone(o)).length + ',' + ('h' in structuredClone(o)); });
t('proxy', () => structuredClone(new Proxy({ a: 1 }, {})));
t('proxy of array', () => structuredClone(new Proxy([1], {})));
t('weakmap', () => structuredClone(new WeakMap()));
t('promise', () => structuredClone(Promise.resolve()));
t('error subclass', () => { class MyErr extends TypeError { constructor(m) { super(m); this.name = 'MyErr'; this.extra = 1; } } const c = structuredClone(new MyErr('m')); return c.constructor.name + ' name=' + c.name + ' extra=' + c.extra; });
t('error custom name', () => { const e = new Error('x'); e.name = 'Foo'; const c = structuredClone(e); return c.constructor.name + ' ' + c.name; });
t('aggregate', () => { const c = structuredClone(new AggregateError([1], 'agg')); return c.constructor.name + ' errors=' + c.errors; });
t('domexception', () => { const c = structuredClone(new DOMException('m', 'AbortError')); return c.constructor.name + ' ' + c.name + ' ' + c.code; });
t('resizable ab', () => { const b = new ArrayBuffer(2, { maxByteLength: 8 }); const c = structuredClone(b); return c.resizable + ' ' + c.maxByteLength; });
t('growable sab', () => { const b = new SharedArrayBuffer(2, { maxByteLength: 8 }); const c = structuredClone(b); return c.growable + ' ' + c.maxByteLength + ' same=' + (c === b); });
t('f16 view', () => typeof Float16Array === 'function' ? structuredClone(new Float16Array([1.5]))[0] : 'no Float16Array');
t('view shares buffer', () => { const b = new ArrayBuffer(8); const o = { x: new Uint8Array(b, 2), y: new DataView(b) }; const c = structuredClone(o); return c.x.buffer === c.y.buffer; });
t('transfer', () => { const b = new ArrayBuffer(4); const c = structuredClone({ b }, { transfer: [b] }); return b.byteLength + ',' + c.b.byteLength; });
t('transfer twice', () => { const b = new ArrayBuffer(4); structuredClone(b, { transfer: [b, b] }); });
t('transfer detached', () => { const b = new ArrayBuffer(4); structuredClone(b, { transfer: [b] }); structuredClone(1, { transfer: [b] }); });
t('transfer sab', () => { const b = new SharedArrayBuffer(4); structuredClone(b, { transfer: [b] }); });
t('date invalid', () => String(structuredClone(new Date(NaN))));
t('map order', () => [...structuredClone(new Map([[2, 'b'], [1, 'a']])).keys()].join());
t('throwing getter', () => structuredClone({ get a() { throw new RangeError('g'); } }));
