// node:stream/consumers text() + lazy more() bridge (pipeline, Readable.from, stream/promises,
// util.promisify custom hooks) compared with Node 24.22.1.
'use strict';

const util = require('node:util');
const Stream = require('node:stream');
const promises = require('node:stream/promises');
const { text } = require('node:stream/consumers');
const { Readable, Writable, Transform, PassThrough, pipeline, finished } = Stream;

async function run() {
  // 1. consumers.text on PassThrough with UTF-8 Buffers, Uint8Arrays, DataView, ArrayBuffer
  const pt = new PassThrough();
  const ab = new Uint8Array([97, 98]).buffer;
  pt.write(Buffer.from('hello '));
  pt.write(new Uint8Array([119, 111, 114, 108, 100, 32]));
  pt.write(new DataView(ab));
  pt.end();
  console.log('text-bufs', await text(pt));

  // 2. Split multibyte UTF-8 (€ = E2 82 AC, 😀 = F0 9F 98 80) across 1-byte chunks
  const euro = Buffer.from('€');
  const smile = Buffer.from('😀');
  const splitRes = await text((async function* () {
    for (const b of euro) yield new Uint8Array([b]);
    for (const b of smile) yield new Uint8Array([b]);
  })());
  console.log('text-multibyte', splitRes, [...splitRes].map((c) => c.codePointAt(0).toString(16)).join(','));

  // 3. Incomplete trailing UTF-8 flushed with { stream: false } -> U+FFFD
  const inc = await text((async function* () {
    yield euro.subarray(0, 2);
  })());
  console.log('text-incomplete', inc.length, inc.codePointAt(0).toString(16));

  // 4. String chunk interleaved with partial UTF-8 bytes
  const mixed = await text((async function* () {
    yield euro.subarray(0, 2);
    yield 'X';
    yield euro.subarray(2, 3);
  })());
  console.log('text-mixed', [...mixed].map((c) => c.codePointAt(0).toString(16)).join(','));

  // 5. Sync iterable & sync iterable yielding Promises & empty iterable
  console.log('text-sync', await text(['foo', Buffer.from('-bar')]));
  console.log('text-sync-p', await text([Promise.resolve('p1'), Promise.resolve(Buffer.from('p2'))]));
  console.log('text-empty', JSON.stringify(await text([])));

  // 6. Non-iterable returns rejected promise (does not throw synchronously)
  let syncThrew = false;
  let rejCode = null;
  try {
    const p = text(123);
    try {
      await p;
    } catch (e) {
      rejCode = e.name;
    }
  } catch {
    syncThrew = true;
  }
  console.log('text-non-iter', syncThrew, rejCode);

  // 7. Error during decode closes async iterator (AsyncIteratorClose), and body error wins if return() throws
  let ret1 = 0;
  let err1 = null;
  try {
    await text({
      [Symbol.asyncIterator]() {
        return {
          next: async () => ({ value: 42, done: false }),
          return: async () => { ret1++; return { value: undefined, done: true }; },
        };
      },
    });
  } catch (e) {
    err1 = e.code;
  }
  console.log('text-close', err1, ret1);

  let ret2 = 0;
  let err2 = null;
  try {
    await text({
      [Symbol.asyncIterator]() {
        return {
          next: async () => ({ value: 42, done: false }),
          return: async () => { ret2++; throw new Error('RETURN_BOOM'); },
        };
      },
    });
  } catch (e) {
    err2 = e.code || e.message;
  }
  console.log('text-close-both-throw', err2, ret2);

  // 8. Non-string return from patched TextDecoder.prototype.decode uses ToPrimitive(default)
  const origDecode = TextDecoder.prototype.decode;
  TextDecoder.prototype.decode = () => ({ toString() { return 'TS'; }, valueOf() { return 'VO'; } });
  const nonStr = await text((async function* () { yield Buffer.from('a'); })());
  TextDecoder.prototype.decode = origDecode;
  console.log('text-non-str', nonStr);

  // 9. Lazy more() bridge: Readable.from, pipeline (cb), promises.pipeline, promises.finished, util.promisify
  const fromStr = await text(Readable.from(['from-', 'ok']));
  console.log('from-text', fromStr);

  const pOut = [];
  await new Promise((res, rej) => {
    pipeline(
      Readable.from(['a', 'b']),
      new Transform({ objectMode: true, transform(c, _e, cb) { cb(null, c.toUpperCase()); } }),
      new Writable({ objectMode: true, write(c, _e, cb) { pOut.push(c); cb(); } }),
      (err) => (err ? rej(err) : res()),
    );
  });
  console.log('pipeline-cb', pOut.join(','));

  const ppOut = [];
  await promises.pipeline(
    Readable.from(['c', 'd']),
    new PassThrough({ objectMode: true }),
    new Writable({ objectMode: true, write(c, _e, cb) { ppOut.push(c); cb(); } }),
  );
  console.log('pipeline-promise', ppOut.join(','));

  const upOut = [];
  await util.promisify(pipeline)(
    Readable.from(['e']),
    new Writable({ objectMode: true, write(c, _e, cb) { upOut.push(c); cb(); } }),
  );
  console.log('pipeline-promisify', upOut.join(','));

  const fp = new PassThrough();
  const finP = util.promisify(finished)(fp);
  fp.resume();
  fp.end('done');
  await finP;
  console.log('finished-promisify', fp.writableFinished, fp.readableEnded);
}

run().catch((e) => { console.error(e); process.exitCode = 1; });
