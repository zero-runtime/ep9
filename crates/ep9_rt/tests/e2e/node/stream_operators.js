// node: 24.22.1
// stress-every: 100
// The operators of node:stream (map, filter, reduce ..): their checks, how many calls run at a time, and how each one
// ends its source.
const s = require('stream');
const { Readable, Writable, Duplex, Transform, PassThrough, compose, duplexPair, pipeline, finished } = s;
const { text, json, arrayBuffer, buffer, blob, bytes } = require('stream/consumers');
const ps = require('stream/promises');
const log = (...a) => console.log(...a);
const E = (e) => (e instanceof SyntaxError ? e.name : `${e?.name} ${e?.code} ${e?.message}`);
const A = async (n, f) => {
  try {
    log(n, await f());
  } catch (e) {
    log(n, E(e), e?.cause && E(e.cause));
  }
};
const R = (a = [1, 2, 3, 4]) => Readable.from(a);
const sleep = (n) => new Promise((ok) => setTimeout(ok, n));
const list = async (r) => {
  const o = [];
  for await (const x of r) o.push(Buffer.isBuffer(x) ? 'B' + x : x);
  return o;
};
const turn = () => new Promise((ok) => setImmediate(() => setImmediate(ok)));
(async () => {
  for (
    const op of [
      'map',
      'filter',
      'forEach',
      'flatMap',
      'some',
      'every',
      'find',
      'reduce',
      'drop',
      'take',
      'toArray',
      'asIndexedPairs',
      'iterator',
      'compose',
    ]
  ) {
    for (
      const a of [
        [],
        [1],
        [null],
        [() => 1, 1],
        [() => 1, { concurrency: 0 }],
        [() => 1, { highWaterMark: -1 }],
        [() => 1, { signal: 1 }],
        [(x) => [x], {}],
        [NaN],
        [-1],
        [2],
        ['2'],
        [1, 5],
        [1, { signal: {} }],
      ]
    ) {
      await A(`${op} ${require('util').inspect(a, { breakLength: Infinity })}`, async () => {
        if (typeof Readable.prototype[op] !== 'function') return 'none';
        let r = R()[op](...a);
        if (r && typeof r.toArray === 'function') return r.toArray();
        if (r && r[Symbol.asyncIterator]) return list(r);
        return r;
      });
    }
  }
  // the order and the number at a time
  {
    let on = 0, most = 0;
    const order = [];
    const r = R([5, 1, 3, 2, 4, 6]).map(async (x, { signal }) => {
      on++;
      most = Math.max(most, on);
      order.push('s' + x, signal.aborted);
      for (let i = 0; i < x; i++) await turn();
      on--;
      return x;
    }, { concurrency: 3 });
    log(await r.toArray(), most, order.length);
  }
  {
    const r = R([1, 2, 3]).map(async (x) => {
      if (x === 2) throw new RangeError('two');
      return x;
    });
    await A('throw in map', () => r.toArray());
    log(r.destroyed);
  }
  {
    const src = R([1, 2, 3, 4, 5]);
    await A('take', () => src.take(2).toArray());
    await turn();
    log(src.destroyed, src.readableEnded);
    const s2 = R([1, 2, 3]);
    await A('some', () => s2.some((x) => x === 2));
    await turn();
    log(s2.destroyed);
    const s3 = R([1, 2]);
    for await (const x of s3.iterator({ destroyOnReturn: false })) {
      log(x);
      break;
    }
    log(s3.destroyed);
    for await (const x of s3) log('again', x);
  }
  {
    const ac = new AbortController();
    const r = R([1, 2, 3]).map(async (x, { signal }) => {
      await new Promise((ok, no) => {
        signal.addEventListener('abort', () => no(new Error('inner')), { once: true });
      });
    }, { signal: ac.signal });
    turn().then(() => ac.abort(new Error('why')));
    await A('abort in map', () => r.toArray());
    await A('aborted toArray', () => R().toArray({ signal: AbortSignal.abort('x') }));
    await A('aborted reduce', () => R().reduce((a, b) => a + b, 0, { signal: AbortSignal.abort() }));
    await A('reduce none', () => R([]).reduce((a, b) => a + b));
    await A('reduce', () => R().reduce((a, b) => a + b));
    await A('reduce init undefined', () => R().reduce((a, b) => String(a) + b, undefined));
  }
  await A('flatMap', () => R([1, 2]).flatMap((x) => [x, x * 10]).toArray());
  await A('flatMap bad', () => R([1]).flatMap((x) => 5).toArray());
  await A('flatMap str', () => R([1]).flatMap(() => 'ab').toArray());
  await A('flatMap stream', () => R([1, 2]).flatMap((x) => R([x, x])).toArray());
  log(Object.keys(s).join(), Object.keys(ps).join(), Object.keys(require('stream/consumers')).join());
  log(Object.getOwnPropertyNames(Readable.prototype).sort().join());
})();
