// The global DOMException (map M4 W6, piece P1 CLONE): node 24's class (a port of
// lib/internal/per_context/domexception.js), and its clone.
const log = (...a) => console.log(...a);
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, e.message); } };
const d = (o, k) => { const x = Object.getOwnPropertyDescriptor(o, k); return x ? [typeof x.value, typeof x.get, x.writable, x.enumerable, x.configurable].join('/') : 'none'; };
t('global', () => [typeof DOMException, DOMException.name, DOMException.length, d(globalThis, 'DOMException'), Object.keys(globalThis).includes('DOMException')].join());
t('chain', () => [Object.getPrototypeOf(DOMException) === Function.prototype, Object.getPrototypeOf(DOMException.prototype) === Error.prototype].join());
t('instance', () => { const e = new DOMException('m', 'AbortError'); return [e.name, e.message, e.code, e instanceof Error, e instanceof DOMException, String(e), Object.prototype.toString.call(e), Object.keys(e).join(':'), Object.getOwnPropertyNames(e).join(':')].join(); });
t('defaults', () => { const e = new DOMException(); return [e.name, j(e.message), e.code].join(); });
t('options', () => { const e = new DOMException('m', { name: 'TimeoutError', cause: 7 }); return [e.name, e.code, e.cause, Object.getOwnPropertyDescriptor(e, 'cause').enumerable].join(); });
t('disused', () => ['DOMStringSizeError', 'NoDataAllowedError', 'ValidationError', 'NotFoundError', 'DataCloneError', 'Other'].map((n) => new DOMException('', n).code).join());
t('constants', () => [DOMException.INDEX_SIZE_ERR, DOMException.DATA_CLONE_ERR, DOMException.prototype.ABORT_ERR, d(DOMException, 'ABORT_ERR'), d(DOMException.prototype, 'TIMEOUT_ERR'), Object.keys(DOMException).length].join());
t('proto', () => [d(DOMException.prototype, 'name'), d(DOMException.prototype, 'code'), d(DOMException.prototype, Symbol.toStringTag), Object.keys(DOMException.prototype).slice(0, 4).join(':')].join());
t('no new', () => DOMException());
t('bad this', () => DOMException.prototype.name);
t('bad this code', () => Object.getOwnPropertyDescriptor(DOMException.prototype, 'code').get.call({}));
t('subclass', () => { class X extends DOMException { constructor() { super('m', 'AbortError'); this.y = 1; } } const x = new X(); return [x.name, x.code, x instanceof X, x.y].join(); });
t('clone', () => { const e = new DOMException('msg', 'DataCloneError'); const c = structuredClone(e); return [c instanceof DOMException, c.name, c.message, c.code, c.stack === e.stack, c !== e].join(); });
t('clone cause', () => { const e = new DOMException('msg', { name: 'AbortError', cause: 1 }); const c = structuredClone(e); return [e.cause, c.cause, c.name].join(); });
t('clone identity', () => { const e = new DOMException('m'); const c = structuredClone([e, e, { e }]); return (c[0] === c[1]) + ' ' + (c[2].e === c[0]); });
t('clone subclass', () => { class X extends DOMException {} const c = structuredClone(new X('m', 'AbortError')); return c.constructor.name + ' ' + c.name; });
t('replaced global', () => { const D = DOMException; globalThis.DOMException = 1; try { structuredClone(() => {}); } catch (e) { return [e.name, e instanceof D].join(); } finally { globalThis.DOMException = D; } });
// String methods changed after DOMException is made: the clone and its DataCloneError call none.
t('changed String methods', () => {
  const { indexOf, slice } = String.prototype;
  const d = new DOMException('m', 'AbortError');
  const ab = new ArrayBuffer(8);
  String.prototype.indexOf = String.prototype.slice = () => { throw new Error('user code'); };
  try {
    const c = structuredClone({ d, ab }, { transfer: [ab] });
    let e;
    try { structuredClone(Symbol('s')); } catch (x) { e = x; }
    return [c.d.name, c.d.message, c.ab.byteLength, ab.detached, e.name, e.code, e.message].join();
  } finally { String.prototype.indexOf = indexOf; String.prototype.slice = slice; }
});
// A stack that is not a string is cloned as a value, with the ids of the whole clone.
t('clone stack value', () => {
  const e = new DOMException('m'); const x = { k: 1 }; e.stack = x;
  const c1 = structuredClone({ e, x }); const c2 = structuredClone({ x, e });
  const n = new DOMException('n'); n.stack = 42;
  const cyc = new DOMException('c'); cyc.stack = { cyc }; const c3 = structuredClone(cyc);
  const inner = new DOMException('i', 'AbortError'); const outer = new DOMException('o'); outer.stack = inner;
  const c4 = structuredClone(outer);
  return [c1.e.stack === c1.x, c2.e.stack === c2.x, structuredClone(n).stack, c3.stack.cyc === c3, c3.message, c4.stack instanceof DOMException, c4.stack.name].join();
});
// The stack is read after the value is written and the transferred buffers are detached.
t('clone stack read last', () => {
  const late = (get) => { const e = new DOMException('m'); Object.defineProperty(e, 'stack', { get, configurable: true }); return e; };
  const b = new ArrayBuffer(4); const o = { a: 1 };
  const c = structuredClone({ e: late(() => { o.b = 2; return 'detached ' + b.detached; }), o, b }, { transfer: [b] });
  const b2 = new ArrayBuffer(4); let r2;
  try { structuredClone({ e: late(() => { throw new Error('boom'); }), b2 }, { transfer: [b2] }); } catch (x) { r2 = x.message; }
  const b3 = new ArrayBuffer(4); let r3;
  try { structuredClone({ e: late(() => () => 1), b3 }, { transfer: [b3] }); } catch (x) { r3 = x.name + ' ' + x.message; }
  return [c.e.stack, j(c.o), r2, b2.detached, r3, b3.detached].join();
});
function j(v) { return JSON.stringify(v); }
