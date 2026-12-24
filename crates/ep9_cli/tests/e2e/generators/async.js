// stress-every: 31
// The generator opcodes in async functions and async generators: the order of the jobs, the
// request queue, yield* and for await.
const out = []; const L = (...a) => out.push(a.map(x => typeof x === 'object' && x ? JSON.stringify(x) : String(x)).join(' '));
const T = { then(r) { L('then'); r('T'); } };
async function f(a, b) { let s = 0; for (let i = 0; i < 3; i++) { s += await i; L('f', a, i); } try { await Promise.reject('no'); } catch (e) { L('c', e); } finally { await 0; L('fin'); } L(await T); return [a, b, s]; }
f(1, { b: 2 }).then(v => L('done', v));
class K { #v = 4; async m(x) { const y = await x; return [this.#v, y, await this.#n()]; } async #n() { throw 'bang'; } async t() { try { return await this.m(1); } catch (e) { return ['t', e]; } } }
new K().t().then(v => L(v));
async function* g(n) { try { for (let i = 0; i < n; i++) { const x = yield i; L('sent', x); } } finally { L('g fin'); await 1; L('g end'); } return 'g'; }
const q = g(3); const rs = [q.next('a'), q.next('b'), q.return('c'), q.next('d'), q.throw('e'), q.return('f')];
rs.forEach((p, i) => p.then(r => L('q', i, r), e => L('q', i, 'x', e)));
async function* d() { const r = yield* g(2); L('r', r); yield* [Promise.resolve(8), 9]; try { yield* { [Symbol.asyncIterator]() { return { next: async v => ({ value: v, done: false }) }; } }; } catch (e) { L(e.name); } }
(async () => { for await (const v of d()) { L('v', v); if (v === 9) break; } const it = d(); L(await it.next()); L(await it.return('x')); L(await it.next()); })();
(async () => { const it = d(); for (let i = 0; i < 5; i++) L('w', await it.next(i)); try { await it.throw('z'); } catch (e) { L('thrown', e.name); } L(await it.next()); })();
let deep = 0; const rec = async n => { if (n) { await null; await rec(n - 1); } deep++; }; rec(100).then(() => L('deep', deep));
(async () => { let s = 0; for (let i = 0; i < 12000; i++) s += await i; L('sum', s); })().then(() => print(out.join('\n')));
