// node:stream: the errors of streams.
// node: 24.22.1
// stress-every: 13
'use strict';
const S = require('stream'); const { Readable, Writable, Transform, PassThrough, Duplex, finished } = S;
const { text } = require('stream/consumers'); const EE = require('events');
const log = (...a) => console.log(...a);
const err = (e) => (e ? `${e.name} ${e.code} ${JSON.stringify(e.message)}` : e);
const steps = [];
const step = (name, f) => steps.push([name, f]);
const wait = (s) => new Promise((r) => finished(s, (e) => r(err(e))));
step('errors', async () => {
  const w = new Writable({ write(c, e, cb) { cb(new Error('no')); } }); w.on('error', (e) => log('error', err(e))); w.write('a', (e) => log('cb', err(e))); w.write('b', (e) => log('cb2', err(e))); log(await wait(w), err(w.errored), w.writableAborted);
  const w2 = new Writable({ write(c, e, cb) { cb(); } }); w2.on('error', (e) => log('error', err(e))); w2.end(); w2.write('late', (e) => log('late', err(e))); log(await wait(w2));
  const r = new Readable({ read() { throw new TypeError('bad read'); } }); r.on('error', (e) => log(err(e))); r.resume(); log(await wait(r));
  const r2 = new Readable({ read() {} }); r2.on('error', (e) => log(err(e))); r2.push(null); r2.push('x'); log(await wait(r2));
  const r3 = new Readable(); r3.on('error', (e) => log(err(e))); r3.resume(); log(await wait(r3));
  const r4 = new Readable({ read() {} }); r4.destroy(); log(await wait(r4));
  for (const f of [() => w.write(null), () => new Writable().write(5), () => new Writable().write('a', 'nope'), () => new Readable({ highWaterMark: -1 }), () => new Readable({ highWaterMark: 'a' }), () => new Writable({ defaultEncoding: 'x' }), () => new Readable({ read() {} }).read(2 ** 31), () => new Writable().setDefaultEncoding('q'), () => finished({}, () => {}), () => finished(r, 5), () => S.addAbortSignal({}, r), () => new Readable().iterator(5)]) { try { f(); log('no throw'); } catch (e) { log(err(e)); } }
  const w3 = new Writable(); w3.on('error', (e) => log(err(e))); w3.pipe(w3); await wait(w3); const w4 = new Writable(); w4.on('error', (e) => log(err(e))); w4.write('a'); await wait(w4);
});
(async () => { for (const [n, f] of steps) { log('== ' + n); try { await f(); } catch (e) { log('THROW', err(e)); } } })();
