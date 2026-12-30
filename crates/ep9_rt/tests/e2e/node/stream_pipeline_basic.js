'use strict';

const Stream = require('node:stream');
const { Readable, Writable, Transform, PassThrough, pipeline, finished } = Stream;
const sp = require('node:stream/promises');
const util = require('node:util');

const isC = (f) => {
  try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; }
};
const fnSig = (f) => `${f.name}|${f.length}|${isC(f)}`;

console.log('promisify-pipe:', util.promisify(pipeline) === sp.pipeline);
console.log('promisify-fin:', util.promisify(finished) === sp.finished);
console.log('sigs:', fnSig(pipeline), fnSig(sp.pipeline), fnSig(sp.finished), fnSig(Readable.from));

(async () => {
  // 1. Callback pipeline (variadic and array form)
  const out1 = [];
  await new Promise((res, rej) => {
    const ret = pipeline(
      Readable.from(['a', 'b', 'c']),
      new Transform({ objectMode: true, transform(c, _e, cb) { cb(null, c.toUpperCase()); } }),
      new Writable({ objectMode: true, write(c, _e, cb) { out1.push(c); cb(); } }),
      (err) => {
        console.log('cb-pipe:', err, out1.join(','), ret instanceof Writable);
        err ? rej(err) : res();
      },
    );
  });

  const outArr = [];
  await new Promise((res, rej) => {
    pipeline(
      [
        Readable.from(['x', 'y']),
        new Writable({ objectMode: true, write(c, _e, cb) { outArr.push(c); cb(); } }),
      ],
      (err) => {
        console.log('arr-pipe:', err, outArr.join(','));
        err ? rej(err) : res();
      },
    );
  });

  // 2. stream/promises.pipeline (variadic, array + options { end: false })
  const wNoEnd = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  await sp.pipeline([Readable.from(['z']), wNoEnd], { end: false });
  console.log('end-false:', wNoEnd.writableEnded);
  wNoEnd.end();

  // 3. Error propagation & all streams destroyed on mid-pipeline error
  const destroyed = [];
  const rErr = new Readable({
    objectMode: true,
    read() { this.push('1'); this.push('2'); },
    destroy(err, cb) { destroyed.push('r:' + (err && err.message)); cb(err); },
  });
  const tErr = new Transform({
    objectMode: true,
    transform(_c, _e, cb) { cb(new Error('mid-boom')); },
    destroy(err, cb) { destroyed.push('t:' + (err && err.message)); cb(err); },
  });
  const wErr = new Writable({
    objectMode: true,
    write(_c, _e, cb) { cb(); },
    destroy(err, cb) { destroyed.push('w:' + (err && err.message)); cb(err); },
  });
  try {
    await sp.pipeline(rErr, tErr, wErr);
  } catch (e) {
    console.log('mid-err:', e.message, 'destroyed:', destroyed.join(','));
  }

  // 4. Premature destination close -> ERR_STREAM_PREMATURE_CLOSE
  const rPrem = new Readable({ objectMode: true, read() {} });
  const wPrem = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  const pPrem = sp.pipeline(rPrem, wPrem);
  wPrem.destroy();
  try {
    await pPrem;
  } catch (e) {
    console.log('premature:', e.code, 'r.destroyed:', rPrem.destroyed);
  }

  // 5. AbortSignal pre-aborted and mid-flight abort
  const acPre = new AbortController();
  acPre.abort('already');
  const rAb1 = new Readable({ read() {} });
  const wAb1 = new Writable({ write(_c, _e, cb) { cb(); } });
  try {
    await sp.pipeline(rAb1, wAb1, { signal: acPre.signal });
  } catch (e) {
    console.log('ab-pre:', e.name, e.code, e.cause, rAb1.destroyed, wAb1.destroyed);
  }

  const acMid = new AbortController();
  const rAb2 = new Readable({ read() {} });
  const wAb2 = new Writable({ write(_c, _e, cb) { cb(); } });
  const pAb2 = sp.pipeline(rAb2, wAb2, { signal: acMid.signal });
  setImmediate(() => acMid.abort('stop-now'));
  try {
    await pAb2;
  } catch (e) {
    console.log('ab-mid:', e.name, e.code, e.cause, rAb2.destroyed, wAb2.destroyed);
  }

  // 6. Piping to closed/destroyed stream -> ERR_STREAM_UNABLE_TO_PIPE
  const rOk = new Readable({ read() { this.push(null); } });
  const wDead = new Writable({ write(_c, _e, cb) { cb(); } });
  wDead.destroy();
  try {
    await sp.pipeline(rOk, wDead);
  } catch (e) {
    console.log('dead-dest:', e.code);
  }

  // 7. Validation errors (sync throw on callback pipeline, rejected promise on promises.pipeline)
  for (const [label, fn] of [
    ['cb-empty', () => pipeline()],
    ['cb-1arg', () => pipeline(() => {})],
    ['cb-bad-cb', () => pipeline(Readable.from([1]), new PassThrough(), 123)],
  ]) {
    try { fn(); } catch (e) { console.log(label, e.name, e.code); }
  }
  for (const [label, fn] of [
    ['p-empty', () => sp.pipeline()],
    ['p-1arg', () => sp.pipeline(Readable.from([1]))],
    ['p-bad-sig', () => sp.pipeline(Readable.from([1]), new PassThrough(), { signal: 42 })],
  ]) {
    try { await fn(); } catch (e) { console.log(label, e.name, e.code); }
  }

  // 8. lastStreamCleanup when last stream is Readable/PassThrough (no lingering error listener)
  const lastPt = new PassThrough({ objectMode: true });
  lastPt.resume();
  await sp.pipeline(Readable.from(['k']), lastPt);
  console.log('last-err-listeners:', lastPt.listenerCount('error'));

  // 9. stream/promises.finished (normal, error, null opts, cleanup: true/false/0/invalid, bad stream)
  const ptFin = new PassThrough();
  const finP = sp.finished(ptFin, { cleanup: true });
  ptFin.resume();
  ptFin.end('ok');
  await finP;
  console.log('fin-cleanup:', ptFin.listenerCount('end'), ptFin.listenerCount('close'));

  const ptNull = new PassThrough();
  ptNull.resume();
  ptNull.end('ok');
  await sp.finished(ptNull, null);
  await sp.finished(ptNull, { cleanup: 0 });
  console.log('fin-null-zero: ok');

  try {
    sp.finished(ptNull, { cleanup: 'bad' });
  } catch (e) {
    console.log('fin-bad-cleanup-sync:', e.name, e.code);
  }
  try {
    await sp.finished({});
  } catch (e) {
    console.log('fin-bad-stream-rej:', e.name, e.code);
  }
})();
