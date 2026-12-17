// Scratch. Order and value checks of Promise.prototype.finally against node.
const log = [];
const L = (x) => log.push(x);
const tick = (name, n) => { let p = Promise.resolve(); for (let i = 0; i < n; i++) p = p.then(() => L(`${name}${i}`)); };
const run = async (name, make) => {
  L(`-- ${name}`); tick('t', 9);
  await new Promise((done) => { try { const p = make(); p.then((v) => { L(`ok ${String(v)}`); done(); }, (e) => { L(`no ${String(e && e.message || e)}`); done(); }); } catch (e) { L(`throw ${e.message}`); done(); } });
  await new Promise((r) => setTimeout(r, 0));
};
const th = (v) => ({ get then() { L('get then'); return (r) => { L('then called'); r(v); }; } });
await run('value', () => Promise.resolve(1).finally(() => 5));
await run('undef', () => Promise.resolve('a').finally(() => { L('cb'); }));
await run('reject', () => Promise.reject(new Error('e1')).finally(() => 5));
await run('throw', () => Promise.resolve(1).finally(() => { throw new Error('e2'); }));
await run('reject+throw', () => Promise.reject(new Error('e1')).finally(() => { throw new Error('e3'); }));
await run('ret promise', () => Promise.resolve(1).finally(() => Promise.resolve(7)));
await run('ret rejected', () => Promise.resolve(1).finally(() => Promise.reject(new Error('e4'))));
await run('reject, ret promise', () => Promise.reject(new Error('e5')).finally(() => Promise.resolve(7)));
await run('ret thenable', () => Promise.resolve(1).finally(() => th(3)));
await run('ret object', () => Promise.resolve(1).finally(() => ({ a: 1 })));
await run('value is object', () => Promise.resolve({ toString: () => 'obj' }).finally(() => 1));
await run('value is thenable later', () => { const o = { toString: () => 'O' }; const p = Promise.resolve(o); o.then = undefined; return p.finally(() => 1); });
await run('pending', () => new Promise((r) => setTimeout(r, 1, 9)).finally(() => L('cb')));
await run('not callable', () => Promise.resolve(1).finally(3));
await run('args', () => Promise.resolve(1).finally(function (...a) { L(`args ${a.length} ${this === undefined}`); }));
await run('chain', () => Promise.resolve(1).finally(() => 1).finally(() => 2).then((v) => v + 1));
class Sub extends Promise {}
await run('subclass', () => { const p = Sub.resolve(1).finally(() => 1); L(p instanceof Sub); return p; });
await run('own then', () => { const p = Promise.resolve(1); p.then = function (a, b) { L('own then'); return Promise.prototype.then.call(this, a, b); }; return p.finally(() => 1); });
const old = Promise.prototype.then;
await run('patched then', () => { let n = 0; Promise.prototype.then = function (a, b) { if (n++ < 1) L('patched'); return old.call(this, a, b); }; const p = Promise.resolve(1).finally(() => 1); Promise.prototype.then = old; return p; });
await run('async fn', async () => { const f = async (i) => { if (i) { await f(i - 1).finally(() => L(`f${i}`)); } return i; }; return f(4); });
console.log(log.join('\n'));
