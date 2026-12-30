'use strict';

const { Readable, Writable, pipeline } = require('node:stream');
const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');

if (!isMainThread) {
  (async () => {
    const out = [];
    for await (const c of Readable.from(['w1', Promise.resolve('w2')])) out.push(c);
    parentPort.postMessage(out.join(','));
  })();
} else {
  (async () => {
    // 1. String, Buffer, opts spreading
    const strChunks = [];
    for await (const c of Readable.from('hello')) strChunks.push(c);
    console.log('str:', JSON.stringify(strChunks));

    const bufChunks = [];
    for await (const c of Readable.from(Buffer.from('buf'))) bufChunks.push(c.toString());
    console.log('buf:', JSON.stringify(bufChunks));

    const nonObj = Readable.from('abc', { objectMode: false });
    console.log('str-non-obj:', nonObj.readableObjectMode);

    // 2. Sync iterable, sync iterable transitioning to async values (Promises & thenables)
    const syncOut = [];
    for await (const c of Readable.from([1, 2, 3])) syncOut.push(c);
    console.log('sync:', syncOut.join(','));

    const mixedOut = [];
    for await (const c of Readable.from([
      1,
      Promise.resolve(2),
      { then(r) { r(3); } },
      4,
      Promise.resolve(5),
    ])) {
      mixedOut.push(c);
    }
    console.log('mixed:', mixedOut.join(','));

    // 3. Async iterable
    const asyncOut = [];
    for await (const c of Readable.from((async function* () { yield 'a'; yield 'b'; })())) {
      asyncOut.push(c);
    }
    console.log('async:', asyncOut.join(','));

    // 4. Null values -> ERR_STREAM_NULL_VALUES (sync, promise-value, async)
    for (const [label, src] of [
      ['null-sync', [null]],
      ['null-prom', [Promise.resolve(null)]],
      ['null-async', (async function* () { yield null; })()],
    ]) {
      const r = Readable.from(src);
      const err = await new Promise((res) => {
        r.on('error', res);
        r.resume();
      });
      console.log(label, err.name, err.code);
    }

    // 5. Invalid iterable -> ERR_INVALID_ARG_TYPE
    for (const bad of [null, undefined, 123, {}]) {
      try {
        Readable.from(bad);
      } catch (e) {
        console.log('bad-iter:', String(bad), e.name, e.code);
      }
    }

    // 6. Destroy calls originalDestroy + iterator.throw (and iterator.return if done: false)
    const log = [];
    const customIt = {
      [Symbol.asyncIterator]() {
        return {
          async next() { return { value: 1, done: false }; },
          async throw(e) {
            log.push('throw:' + e.message);
            return { value: Promise.resolve().then(() => log.push('tv')), done: false };
          },
          async return() {
            log.push('return');
            return { value: Promise.resolve().then(() => log.push('rv')), done: true };
          },
        };
      },
    };
    const rClose = Readable.from(customIt, {
      destroy(err, cb) {
        log.push('origDestroy:' + (err && err.message));
        cb(err);
      },
    });
    rClose.on('error', (e) => log.push('err:' + e.message));
    rClose.once('data', () => rClose.destroy(new Error('boom')));
    await new Promise((res) => rClose.on('close', res));
    console.log('close-seq:', log.join(','));

    // 7. Destroy error + close error -> AggregateError via aggregateTwoErrors
    const badCloseIt = {
      [Symbol.iterator]() {
        return {
          next() { return { value: 1, done: false }; },
          return() { throw new Error('close-err'); },
        };
      },
    };
    const rAgg = Readable.from(badCloseIt);
    const aggErr = await new Promise((res) => {
      rAgg.on('error', res);
      rAgg.once('data', () => rAgg.destroy(new Error('destroy-err')));
    });
    console.log('agg:', aggErr.name, aggErr.message, aggErr.errors.map((e) => e.message).join('+'));

    // 8. Replaced hooks (readable.push, process.nextTick, src.pipe)
    const rHook = Readable.from(['h1', 'h2']);
    const origPush = rHook.push.bind(rHook);
    const pushSeen = [];
    rHook.push = function (c) {
      pushSeen.push(c);
      return origPush(c);
    };
    const hookOut = [];
    for await (const c of rHook) hookOut.push(c);
    console.log('push-hook:', pushSeen.join(','), 'out:', hookOut.join(','));

    // 9. Subclass & detached Readable.from
    class SubR extends Readable {}
    const sr = SubR.from(['s1']);
    const { from } = Readable;
    const dr = from(['d1']);
    console.log('sub-detached:', sr instanceof SubR, sr instanceof Readable, dr instanceof Readable);

    // 10. vm realm + worker thread
    const vmRes = await vm.runInNewContext(
      '(async () => { const a = []; for await (const c of Readable.from(["v1", "v2"])) a.push(c); return a.join(","); })()',
      { Readable },
    );
    console.log('vm:', vmRes);

    const w = new Worker(__filename);
    const wMsg = await new Promise((res, rej) => {
      w.on('message', res);
      w.on('error', rej);
    });
    await w.terminate();
    console.log('worker:', wMsg);
  })();
}
