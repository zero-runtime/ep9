// stream.pipeline, node:stream/promises and Readable.from.
// node: 24.22.1
// stress-every: 80
'use strict';
const S = require('stream'); const { Readable, Writable, Transform, PassThrough, pipeline } = S;
const sp = require('stream/promises'); const util = require('util'); const { text } = require('stream/consumers');
const log = (...a) => console.log(...a);
const err = (e) => (e ? `${e.name} ${e.code} ${JSON.stringify(e.message)}${e.cause === undefined ? '' : ` ${e.cause}`}` : String(e));
const t = async (f) => { try { return await f(); } catch (e) { return err(e); } };
const sink = (name) => new Writable({ write(c, e, cb) { log(name, String(c)); cb(); }, final(cb) { log(name, 'final'); cb(); } });
const upper = () => new Transform({ transform(c, e, cb) { cb(null, String(c).toUpperCase()); } });
const steps = [
  ['names', () => log(Object.keys(sp).join(), S.promises === sp, util.promisify(pipeline) === sp.pipeline, util.promisify(S.finished) === sp.finished, pipeline.length, sp.pipeline.length, sp.finished.length, sp.finished.name, sp.pipeline.name)],
  ['streams', async () => { log(await sp.pipeline(Readable.from(['a', 'b']), upper(), sink('s'))); await new Promise((r) => { const last = pipeline(Readable.from('text'), upper(), sink('cb'), (e, v) => { log(err(e), v); r(); }); log(last instanceof Writable); }); }],
  ['functions', async () => { log(await sp.pipeline(async function* () { yield 'x'; yield 'y'; }, async function* (src) { for await (const c of src) yield c + c; }, async (src) => { let s = ''; for await (const c of src) s += c; return s; })); log(await sp.pipeline(['p', 'q'], async function* (src, { signal }) { log(signal instanceof AbortSignal, signal.aborted); yield* src; }, sink('f'))); await new Promise((r) => { const out = pipeline(['1', '2'], async function* (s) { yield* s; }, (e) => { log(err(e)); r(); }); out.on('data', (d) => log('out', String(d))); }); }],
  ['errors', async () => {
    log(await t(() => sp.pipeline(new Readable({ read() { this.destroy(new Error('source')); } }), upper(), sink('e1'))));
    log(await t(() => sp.pipeline(Readable.from(['a']), new Transform({ transform(c, e, cb) { cb(new Error('middle')); } }), sink('e2'))));
    log(await t(() => sp.pipeline(Readable.from(['a']), new Writable({ write(c, e, cb) { cb(new Error('target')); } }))));
    log(await t(() => sp.pipeline(async function* () { yield 1; throw new Error('generator'); }, new Writable({ objectMode: true, write(c, e, cb) { cb(); } }))));
    log(await t(() => sp.pipeline(Readable.from(['a']), async () => { throw new Error('last'); })));
    log(await t(() => sp.pipeline(() => 5, sink('e3')))); log(await t(() => sp.pipeline(['a'], () => 5, sink('e4')))); log(await t(() => sp.pipeline(['a'], () => 5)));
    log(await t(() => sp.pipeline(['a']))); log(await t(() => sp.pipeline())); log(await t(() => pipeline(['a'], sink('x')))); log(await t(() => pipeline()));
    const w = sink('early'); const p = sp.pipeline(new Readable({ read() {} }), w); setImmediate(() => w.destroy()); log(await t(() => p));
    const closed = new PassThrough(); closed.destroy(); await new Promise(setImmediate); log(await t(() => sp.pipeline(Readable.from(['a']), closed)));
  }],
  ['signal and end', async () => {
    const ac = new AbortController(); const p = sp.pipeline(new Readable({ read() {} }), sink('never'), { signal: ac.signal }); setImmediate(() => ac.abort('why')); log(await t(() => p));
    log(await t(() => sp.pipeline(Readable.from(['a']), sink('no'), { signal: AbortSignal.abort('before') }))); log(await t(() => sp.pipeline(['a'], sink('bad'), { signal: 5 })));
    const w = sink('open'); await sp.pipeline(Readable.from(['a']), w, { end: false }); log(w.writableEnded); w.end('more'); await sp.finished(w); log(w.writableFinished);
  }],
  ['back pressure', async () => { let n = 0; await sp.pipeline(async function* () { for (let i = 0; i < 40; i++) yield Buffer.alloc(100, 97 + i % 26); }, new PassThrough({ highWaterMark: 250 }), new Writable({ highWaterMark: 150, write(c, e, cb) { n += c.length; setImmediate(cb); } })); log(n); }],
  ['from', async () => {
    log(await text(Readable.from('abc')), await text(Readable.from(Buffer.from('buf'))), await text(Readable.from(new Set(['x', 'y']))), await text(Readable.from([Promise.resolve('p'), 'q'])));
    const seen = []; for await (const v of Readable.from([1, { a: 1 }, [2]])) seen.push(v); log(JSON.stringify(seen));
    for (const v of [null, undefined, 5, {}]) log(await t(() => Readable.from(v))); log(await t(async () => { for await (const v of Readable.from([1, null])) log(v); })); log(await t(async () => { for await (const v of Readable.from([Promise.reject(new Error('rejected'))])) log(v); }));
    const r = Readable.from((function* () { try { yield 1; yield 2; } finally { log('closed'); } })()); for await (const v of r) { log(v); break; } await new Promise(setImmediate);
    const b = Readable.from(['a'], { objectMode: false }); log(b.readableObjectMode, b.readableHighWaterMark, Readable.from([1]).readableHighWaterMark);
  }],
  ['finished', async () => { const r = Readable.from(['a']); r.resume(); log(await sp.finished(r), r.listenerCount('end')); const q = new Readable({ read() {} }); const p = sp.finished(q, { cleanup: true }); q.destroy(new Error('gone')); log(await t(() => p), q.listenerCount('error')); log(await t(() => sp.finished(q, { cleanup: 5 })), await t(() => sp.finished(5))); }],
];
(async () => { for (const [n, f] of steps) { log('== ' + n); await f(); } })();
