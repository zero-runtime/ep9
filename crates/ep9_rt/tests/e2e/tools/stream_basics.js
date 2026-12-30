// node:stream: objects, bytes, writable and transform streams, as fast-glob and merge2 use them.
// node: 24.22.1
// stress-every: 15
'use strict';
const S = require('stream'); const { Readable, Writable, Transform, PassThrough, Duplex, finished } = S;
const { text } = require('stream/consumers'); const EE = require('events');
const log = (...a) => console.log(...a);
const err = (e) => (e ? `${e.name} ${e.code} ${JSON.stringify(e.message)}` : e);
log(typeof S, S.name, S.Stream === S, Object.keys(Readable.prototype).filter((k) => k !== 'compose').length, Object.keys(Writable.prototype).length, S.getDefaultHighWaterMark(true));
log(new PassThrough() instanceof Writable, new PassThrough() instanceof Readable, {} instanceof Writable, new Readable() instanceof Writable, new Writable() instanceof EE, Writable[Symbol.hasInstance].name);
const steps = [];
const step = (name, f) => steps.push([name, f]);
const wait = (s) => new Promise((r) => finished(s, (e) => r(err(e))));
step('object readable + merge', async () => {
  // As merge2 and fast-glob use them.
  const out = new PassThrough({ objectMode: true }); const evs = []; out.setMaxListeners(0);
  const mk = (n, k) => { let i = 0; return new Readable({ objectMode: true, read() { this.push(i < k ? n + i++ : null); } }); };
  const srcs = [mk('a', 3), mk('b', 20), mk('c', 0)]; let left = srcs.length;
  for (const s of srcs) { s.on('end', () => { evs.push('end'); if (--left === 0) out.end(); }); s.pipe(out, { end: false }); }
  const got = []; for await (const x of out) got.push(x); log(got.join(), evs.join());
});
step('bytes', async () => {
  const r = new Readable({ read() {} }); r.push('héllo '); r.push(Buffer.from('wörld')); r.push(new Uint8Array([33, 0xe2])); r.push(new Uint8Array([0x82, 0xac])); r.push(null);
  log(await text(r));
  const r2 = new Readable({ read() {} }); r2.push('abcdefgh'); r2.push('ij'); log(r2.read(3), r2.read(6), r2.read(5), r2.readableLength, r2.read()); r2.push(null); r2.on('end', () => log('end2')); log(r2.read()); await wait(r2);
  const r3 = new Readable({ highWaterMark: 4, read(n) { log('read', n); this.push('xy'); if (++this.k === 4) this.push(null); } }); r3.k = 0; for await (const c of r3) log(String(c), r3.readableFlowing, r3.readableHighWaterMark);
  const r4 = new Readable({ read() {} }); r4.push('b'); r4.unshift('a'); r4.push(null); log(String(r4.read()));
});
step('writable', async () => {
  const w = new Writable({ highWaterMark: 5, write(c, e, cb) { log('w', String(c), e); setImmediate(cb); }, final(cb) { log('final'); cb(); } });
  for (const ev of ['drain', 'finish', 'close', 'prefinish', 'error', 'pipe', 'unpipe']) w.on(ev, () => log('ev', ev));
  log(w.write('abc'), w.write('def', () => log('cb def')), w.writableLength, w.writableNeedDrain, w.write('zz', 'latin1')); w.end('fin', () => log('end cb')); log(w.writable, w.writableEnded, w.writableFinished); log(await wait(w), w.destroyed);
  const v = new Writable({ writev(cs, cb) { log('writev', cs.map((c) => String(c.chunk) + c.encoding).join('|')); process.nextTick(cb); }, decodeStrings: false }); v.cork(); v.write('1'); v.write('2'); v.uncork(); v.write('3'); v.write('4'); v.end(); log(await wait(v));
});
step('transform', async () => {
  const t = new Transform({ transform(c, e, cb) { this.push(String(c).toUpperCase()); cb(null, '-'); }, flush(cb) { cb(null, 'END'); } }); t.write('ab'); t.write('cd'); t.end(); log(await text(t));
  const t2 = new Transform({ objectMode: true, highWaterMark: 1, transform(o, e, cb) { setTimeout(() => cb(null, { v: o.v * 2 }), 1); } }); for (let i = 0; i < 4; i++) log(t2.write({ v: i })); t2.end(); for await (const o of t2) log(o);
});
(async () => { for (const [n, f] of steps) { log('== ' + n); try { await f(); } catch (e) { log('THROW', err(e)); } } })();
