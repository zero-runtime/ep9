// yield* over each kind of inner iterator, ended by return and by throw.
const L = (...a) => print(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
const step = (it, m, v) => { try { const r = it[m](v); L(m, r.value, r.done); } catch (e) { L(m, 'threw', e instanceof Error ? e.name + ': ' + e.message : e); } };
const inner = {
  array: () => [1, 2], string: () => 'a\u{1F600}', set: () => new Set([1, 2]), map: () => new Map([[1, 2]]), typed: () => new Uint8Array([7, 8]),
  args: () => (function () { return arguments; })(3, 4), hole: () => [, 1],
  gen: () => (function* () { try { const x = yield 'g'; L('got', x); yield x; } catch (e) { L('caught', e); yield 'c'; } finally { L('fin'); } return 'r'; })(),
  full: () => ({ i: 0, [Symbol.iterator]() { return this; }, next(v) { L('n', v); return { value: this.i, done: this.i++ > 1 }; }, return(v) { L('r', v); return { value: 'R', done: true }; }, throw(v) { L('t', v); return { value: 'T', done: false }; } }),
  bare: () => ({ [Symbol.iterator]() { return { next: () => ({ value: 1, done: false }) }; } }),
  keeps: () => ({ [Symbol.iterator]() { return { next: () => ({ value: 1, done: false }), return: () => ({ value: 'no', done: false }) }; } }),
  notobj: () => ({ [Symbol.iterator]() { return { next: () => 5 }; } }),
  getter: () => ({ [Symbol.iterator]() { return { next: () => ({ get done() { L('done?'); return false; }, get value() { L('value?'); return 'v'; } }) }; } }),
};
function* d(x) { try { const r = yield* x; L('result', r); yield 'after'; } finally { L('outer fin'); } }
for (const k of Object.keys(inner)) for (const end of ['return', 'throw']) {
  L('--', k, end);
  const it = d(inner[k]()); step(it, 'next', 'first'); step(it, 'next', 'second'); step(it, end, 'E'); step(it, 'next', 'last'); step(it, 'next');
}
function* chain(n) { if (n) yield* chain(n - 1); else { yield 1; try { yield 2; } finally { yield 3; } } return n; }
const c = chain(50); step(c, 'next'); step(c, 'next'); step(c, 'return', 'q'); step(c, 'next'); step(c, 'next');
