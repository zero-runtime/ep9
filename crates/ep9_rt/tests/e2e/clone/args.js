// structuredClone's argument checks (map M4 W6, piece P1 CLONE): node's webidl codes and
// messages, the transfer list read through the iterator protocol, and the global itself.
const log = (...a) => console.log(...a);
const t = (name, f) => { try { log(name, '->', f()); } catch (e) { log(name, '-> throws', e.name, e.code, JSON.stringify(e.message), e instanceof Error); } };
t('typeof', () => [typeof structuredClone, structuredClone.name, structuredClone.length].join());
t('global', () => { const x = Object.getOwnPropertyDescriptor(globalThis, 'structuredClone'); return [typeof x.value, x.writable, x.enumerable, x.configurable, Object.keys(globalThis).includes('structuredClone')].join(); });
t('no args', () => structuredClone());
t('undefined', () => structuredClone(undefined));
t('options 1', () => structuredClone(1, 1));
t('options string', () => structuredClone(1, 's'));
t('options function', () => structuredClone(1, () => {}));
t('options null', () => structuredClone(1, null));
t('transfer undefined', () => structuredClone(1, { transfer: undefined }));
t('transfer 1', () => structuredClone(1, { transfer: 1 }));
t('transfer object', () => structuredClone(1, { transfer: {} }));
t('transfer string', () => structuredClone(1, { transfer: 'ab' }));
t('transfer null', () => structuredClone(1, { transfer: null }));
t('transfer [1]', () => structuredClone(1, { transfer: [1] }));
t('transfer [ab, 1]', () => structuredClone(1, { transfer: [new ArrayBuffer(1), 1] }));
t('transfer getter', () => structuredClone(1, { get transfer() { throw new Error('g'); } }));
t('transfer iterator throws', () => structuredClone(1, { transfer: { [Symbol.iterator]() { throw new Error('it'); } } }));
t('transfer iterator', () => { const b = new ArrayBuffer(2); let n = 0; const it = { [Symbol.iterator]() { return { next() { n++; return n === 1 ? { value: b, done: false } : { done: true }; } }; } }; const c = structuredClone(b, { transfer: it }); return [b.byteLength, c.byteLength, n].join(); });
t('transfer bad next', () => structuredClone(1, { transfer: { [Symbol.iterator]() { return { next: 1 }; } } }));
t('transfer bad result', () => structuredClone(1, { transfer: { [Symbol.iterator]() { return { next() { return 1; } }; } } }));
t('set global', () => { const f = structuredClone; globalThis.structuredClone = 5; const r = [structuredClone, Object.getOwnPropertyDescriptor(globalThis, 'structuredClone').enumerable].join(); globalThis.structuredClone = f; return r; });
