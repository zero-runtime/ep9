// Scratch. More cases of Promise.prototype.finally against node: what the fast path of v-finrs.patch skips.
const log = [];
const L = (x) => log.push(x);
const tick = (name, n) => { let p = Promise.resolve(); for (let i = 0; i < n; i++) p = p.then(() => L(`${name}${i}`)); };
const run = async (name, make) => {
  L(`-- ${name}`); tick('t', 9);
  await new Promise((done) => { try { const p = make(); p.then((v) => { L(`ok ${String(v)}`); done(); }, (e) => { L(`no ${String(e && e.message || e)}`); done(); }); } catch (e) { L(`throw ${e.message}`); done(); } });
  await new Promise((r) => setTimeout(r, 0));
};
const then = Promise.prototype.then;
await run('callback gives a promise with its own then', () => Promise.resolve(1).finally(() => { const q = Promise.resolve(7); q.then = function (a, b) { L('own then of q'); return then.call(this, a, b); }; return q; }));
class Sub extends Promise { then(a, b) { L('Sub then'); return super.then(a, b); } }
await run('callback gives a subclass promise', () => Promise.resolve(1).finally(() => Sub.resolve(7)));
await run('then is patched in the callback', () => Promise.resolve(1).finally(() => { let n = 0; Promise.prototype.then = function (a, b) { if (n++ < 2) L('patched then'); return then.call(this, a, b); }; queueMicrotask(() => { queueMicrotask(() => { Promise.prototype.then = then; }); }); return 5; }));
await run('then is patched after the call of finally', () => { const p = Promise.resolve(1).finally(() => 5); let n = 0; Promise.prototype.then = function (a, b) { if (n++ < 3) L('patched then 2'); return then.call(this, a, b); }; queueMicrotask(() => { queueMicrotask(() => { queueMicrotask(() => { Promise.prototype.then = then; }); }); }); return { then: (a, b) => then.call(p, a, b) }; });
await run('the value gets a then getter', () => { const o = { toString: () => 'O' }; const p = Promise.resolve(o); Object.defineProperty(o, 'then', { get() { L('get then of the value'); return undefined; }, configurable: true }); return p.finally(() => 1); });
await run('constructor is patched in the callback', () => Promise.resolve(1).finally(() => { const q = Promise.resolve(7); Object.defineProperty(q, 'constructor', { get() { L('get constructor of q'); return Promise; } }); return q; }));
await run('finally on a thenable', () => Promise.prototype.finally.call({ then(a, b) { L(`then ${typeof a} ${typeof b}`); return Promise.resolve('T'); } }, () => 1));
await run('nested async', async () => { const f = async (i) => { if (i === 0) throw new Error('deep'); try { return await f(i - 1).finally(() => L(`f${i}`)); } finally { L(`g${i}`); } }; return f(3); });
console.log(log.join('\n'));
