// node:stream: pipes, flowing mode, duplex, state, the old API and AbortSignal.
// node: 24.22.1
// stress-every: 12
'use strict';
const S = require('stream'); const { Readable, Writable, Transform, PassThrough, Duplex, finished } = S;
const { text } = require('stream/consumers'); const EE = require('events');
const log = (...a) => console.log(...a);
const err = (e) => (e ? `${e.name} ${e.code} ${JSON.stringify(e.message)}` : e);
const steps = [];
const step = (name, f) => steps.push([name, f]);
const wait = (s) => new Promise((r) => finished(s, (e) => r(err(e))));
step('pipe errors', async () => {
  const src = new Readable({ read() {} }); const dst = new Writable({ write(c, e, cb) { cb(new Error('dst')); } }); dst.on('error', (e) => log('dst', err(e))); src.pipe(dst); dst.on('unpipe', () => log('unpipe')); src.push('a'); await wait(dst); log(src.readableFlowing, src.listenerCount('data'));
  const a = new Readable({ read() {} }), b = new PassThrough(), c = new PassThrough(); a.pipe(b); a.pipe(c); a.push('q'); a.push(null); log(await text(b), await text(c)); a.unpipe();
});
step('flow', async () => {
  const r = new Readable({ read() {} }); const seen = []; r.on('data', (d) => seen.push('d' + d)); r.pause(); r.push('1'); await null; log(r.isPaused(), seen.join()); r.on('pause', () => seen.push('p')); r.on('resume', () => seen.push('r')); r.resume(); r.push('2'); await new Promise(setImmediate); r.pause(); r.push('3'); await new Promise(setImmediate); r.on('readable', () => { let c; while ((c = r.read()) !== null) seen.push('R' + c); }); await new Promise(setImmediate); r.push(null); await wait(r); log(seen.join());
  const r2 = new Readable({ read() {} }); r2.push('z'); r2.push(null); r2.once('readable', () => log('once', String(r2.read()))); await wait(r2.resume());
});
step('duplex', async () => {
  const d = new Duplex({ read() { this.push('r'); this.push(null); }, write(c, e, cb) { log('dw', String(c)); cb(); }, allowHalfOpen: false }); d.on('end', () => log('d end')); d.on('finish', () => log('d finish')); d.on('close', () => log('d close')); d.write('x'); log(await text(d)); await new Promise(setImmediate); log(d.destroyed, d.writableFinished);
  const c = new Duplex({ construct(cb) { log('construct'); setImmediate(cb); }, read() { this.push(null); }, write(x, e, cb) { log('late write', String(x)); cb(); } }); c.write('q'); c.end(); c.resume(); log(await wait(c));
});
step('state', async () => { const r = new Readable({ objectMode: true, read() {} }); r.push(1); const s = r._readableState; log(s.objectMode, s.length, s.ended, s.flowing, s.buffer, s.pipesCount, s.sync, s.reading, S.isReadable(r), S.isErrored(r), S.isDisturbed(r), S.isDestroyed(r), S.isWritable(new Writable())); r.destroy(new Error('E')); r.on('error', () => {}); await wait(r); log(S.isErrored(r), S.isReadable(r), r.readableAborted, r.closed); });
step('legacy', async () => { const a = new S(); const b = new S(); b.writable = true; b.write = (c) => log('L', c); b.end = () => log('L end'); a.pipe(b); a.emit('data', 5); a.emit('end'); const w = new Readable({ read() {} }).wrap(Object.assign(new EE(), { pause() {}, resume() {} })); log(typeof w._read); });
step('abort', async () => { const ac = new AbortController(); const r = new Readable({ read() {}, signal: ac.signal }); r.on('error', (e) => log(err(e), e.cause === ac.signal.reason)); ac.abort(); log(await wait(r)); const ac2 = new AbortController(); const p = new PassThrough(); finished(p, { signal: ac2.signal }, (e) => log('fin', err(e))); ac2.abort('why'); await new Promise(setImmediate); await new PassThrough()[Symbol.asyncDispose](); });
step('unknown encoding', () => {
  for (const e of [{}, { a: { b: 1 } }, Symbol('x'), null, 5, 'nope', [1], () => {}]) for (const f of [(w) => w.setDefaultEncoding(e), (w) => w.write('a', e)]) try { f(new Writable({ write(c, x, cb) { cb(); } })); log('ok'); } catch (x) { log(x.name, x.code, x.message); }
});
(async () => { for (const [n, f] of steps) { log('== ' + n); try { await f(); } catch (e) { log('THROW', err(e)); } } })();
