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
function j(v) { return JSON.stringify(v); }
